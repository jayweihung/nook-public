//! 晶片頁左欄的「範例」（#687，型別和下載在 nook_core::eda）：上面搜尋框和來源篩選，底下照難度一級一段（#854，
//! 範例收到上千個：打開那一級才拿、一次 50 個、按「再載入」拿下一頁，清單只拿摘要、點開才拿完整內容），
//! 點一個就把要開的檔下載到快取（核過 sha256），用晶片頁同一條 chip_open 打開 `open` 那個檔，底下說比喻、看哪裡、術語；
//! 點開的範例底下固定五步 SystemC 模型 → RTL → 波形 → 電路圖 → 版圖（nook_core::eda::STEPS，缺的灰掉寫原因），
//! 有登記設計的接著放模擬的鈕和紀錄（#782：原本另一塊「模擬」列的設計就是這幾個範例的，併進來；
//! 不屬任何範例的設計留在「我的設計」）。

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable, Icon, Sizable};
use gpui_kit::{
    div, prelude::*, rgb, AnyElement, Context, Entity, FontWeight, SharedString, Subscription,
    Window,
};
use nook_core::api::{ApiError, Client};
use nook_core::eda::{self, ExBrowse, ExPage, ExQuery, Example, EX_PAGE};
use nook_core::natasha::design_query;

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::tabs::Tab;
use crate::theme::{px, tx, Tokens};
use crate::wiki::today;
use crate::{late, ui, Root};
use nook_core::spot::InChip;

/// 打字停多久才搜
const TYPE_MS: u64 = 300;

#[derive(Default)]
pub(crate) struct Examples {
    /// 清單（#854）：搜尋、來源篩選、各級一段，打開才拿、按「再載入」拿下一頁
    browse: ExBrowse,
    /// 點開過、拿了完整內容（檔、說明）的範例，照 id
    pub(super) full: HashMap<String, Example>,
    /// 正在拿各級個數
    loading: bool,
    /// 搜尋框（第一次畫晶片頁時建，要 window）
    query: Option<Entity<InputState>>,
    _query_sub: Option<Subscription>,
    /// 打一個字加一：停下來 TYPE_MS 還是同一個才搜
    typed: u64,
    /// 點開的那個（左欄標起來）
    pick: Option<String>,
    /// 那個是在底下各級點的（不是「照順序學」）：兩邊都有時展開在點的地方
    low: bool,
    /// 點了哪個範例的「今天再考」：檔拿到後直接開那一題
    drill: Option<String>,
    /// 哪一天拿的「做到第幾個」；答了題就清掉，下次畫再拿。沒拿成當天不再問，按「重新整理」再拿
    labs_day: Option<i64>,
    /// 從範例打開過的檔 → 是哪個範例：說明、Natasha 的對話串都照現在開的檔找，從「開過的」、「返回」點回來也認得。
    /// 不照 pick：點了別的範例下載失敗時，pick 換了但畫面還是原來的檔
    shown: HashMap<PathBuf, String>,
    /// 正在下載的那個
    pub(super) fetching: Option<String>,
    /// 最後一次要開的（哪個檔、指到哪）：再試一次照它
    asked: Option<(Example, Option<InChip>)>,
    /// 沒打開的那個和原因：寫在它那一排、那張卡底下，不寫在離得遠的最上面
    pub(super) bad: Option<(String, SharedString)>,
    /// 讀不到清單
    note: Option<SharedString>,
    /// 按過標題收合、展開；None 照預設（沒開檔或正在看範例才展開）
    open: Option<bool>,
}

impl Examples {
    /// 拿過完整內容的先用，沒有用清單上的摘要
    pub(super) fn get(&self, id: &str) -> Option<&Example> {
        self.full.get(id).or_else(|| self.browse.find(id))
    }

    /// 知道的範例（點開過的和清單上拿到的；同一個可能出現兩次）
    pub(super) fn known(&self) -> impl Iterator<Item = &Example> {
        self.full.values().chain(self.browse.all())
    }
}

impl Root {
    /// 給 Natasha 的設計名（[`Example::seen_name`]）是 `seen` 的範例標題：「在聊：…」寫範例名不寫代號
    pub(crate) fn chip_example_title(&self, seen: &str) -> Option<String> {
        (self.chip.ex.known())
            .find(|e| e.seen_name() == seen)
            .map(|e| e.title.clone())
    }

    /// 左欄點開的範例（沒開檔時 Natasha 就當他在看這個）。之後又在「我的設計」選了別的就不算：
    /// 點有設計的範例會一起換 sim.pick，兩個對不上就是後來另外選的
    pub(super) fn ex_picked(&self) -> Option<&Example> {
        let e = &self.chip.ex;
        let x = e.get(e.pick.as_deref()?)?;
        let moved = !x.is_summary() && x.design.is_some() && x.design != self.chip.sim.pick;
        (!moved).then_some(x)
    }

    /// 開著的這個檔是哪個範例的：從範例打開過的，或按「跑模擬」跑出來、設計就是那個範例的波形
    /// （分頁、板子、動手題才不會一跑完就不見）
    pub(super) fn ex_of(&self, path: &Path) -> Option<&Example> {
        let e = &self.chip.ex;
        match e.shown.get(path) {
            Some(id) => e.get(id),
            None => self.ex_of_design(self.sim_design_of_wave(path)?),
        }
    }

    /// 用這個設計的範例；左欄點開的那個優先
    fn ex_of_design(&self, design: &str) -> Option<&Example> {
        let mine = |x: &&Example| x.design.as_deref() == Some(design);
        (self.ex_picked().filter(mine)).or_else(|| self.chip.ex.known().find(mine))
    }

    /// 自己撥開關跑出來的波形，也算這個範例的
    pub(super) fn ex_shown(&mut self, path: &Path, id: &str) -> Option<&Example> {
        self.chip.ex.shown.insert(path.to_owned(), id.to_owned());
        self.chip.ex.get(id)
    }

    /// 給 Natasha 看的（#1196）：還沒開檔時晶片頁的範例清單（開著檔是空的）（學習路線、各級、展開那級的範例名）。
    /// 只送後端的範例，「我的設計」和這台的檔不送
    pub(crate) fn ex_seen(&self) -> Vec<String> {
        if self.chip.cur.is_some() {
            return Vec::new();
        }
        let b = &self.chip.ex.browse;
        let mut out = vec!["晶片頁的範例清單".to_owned()];
        if !b.q.trim().is_empty() {
            out.push(format!("搜尋「{}」", b.q.trim()));
        }
        let route = b.route();
        if !route.is_empty() {
            out.push("【照順序學】".to_owned());
            out.extend(route.iter().map(|x| match &x.path {
                Some(p) => format!("{} {}", p.no, x.title),
                None => x.title.clone(),
            }));
        }
        for s in b.sections.iter().flatten() {
            out.push(format!("【{}】{} 個", s.level, s.count));
            if s.open {
                out.extend(s.items.iter().map(|x| x.title.clone()));
            }
        }
        out
    }

    /// 正在下載範例的檔
    pub(super) fn ex_busy(&self) -> bool {
        self.chip.ex.fetching.is_some()
    }

    /// 拿到一個範例的完整內容
    pub(super) fn ex_keep(&mut self, x: Example) {
        self.chip.ex.full.insert(x.id.clone(), x);
    }

    /// 左欄點開的範例底下現在畫著這個設計的模擬
    pub(super) fn ex_shows_sim(&self, design: &str) -> bool {
        self.chip.ex.open != Some(false)
            && (self.ex_picked()).is_some_and(|x| x.design.as_deref() == Some(design))
    }

    /// 範例那塊寫著的錯（讀不到清單、下載失敗）
    pub(super) fn ex_note(&self) -> Option<&str> {
        let e = &self.chip.ex;
        (e.note.as_ref().or(e.bad.as_ref().map(|b| &b.1))).map(|s| s.as_ref())
    }

    /// 每次畫晶片頁：搜尋框還沒建就建，清單還沒讀就讀
    pub(super) fn ex_prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chip.ex.query.is_none() {
            let q =
                cx.new(|cx| InputState::new(window, cx).placeholder("找範例：名稱、說明、標籤"));
            let sub = cx.subscribe_in(&q, window, |r, _, ev: &InputEvent, _, cx| {
                if let InputEvent::Change = ev {
                    r.ex_typed(cx);
                }
            });
            (self.chip.ex.query, self.chip.ex._query_sub) = (Some(q), Some(sub));
        }
        let e = &self.chip.ex;
        if e.browse.sections.is_none() && !e.loading && e.note.is_none() && self.api.is_some() {
            self.ex_load(cx);
        }
        let e = &self.chip.ex;
        if !e.browse.route().is_empty() && e.labs_day != Some(today()) {
            self.ex_load_labs(cx);
        }
        self.cm_tick(cx);
    }

    /// 答了一題：「做到第幾個」要重拿
    pub(super) fn ex_labs_changed(&mut self) {
        self.chip.ex.labs_day = None;
        self.cm_changed();
    }

    /// 照順序學每個做到哪；拿不到就不寫，不吵
    fn ex_load_labs(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        self.chip.ex.labs_day = Some(today());
        let n = self.wait("ex-labs", cx);
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = (cx.background_executor())
                .spawn(async move { a.eda_path_labs() })
                .await;
            let _ = this.update(cx, |r, cx| {
                if let (true, true, Ok(l)) = (r.same_api(&api), r.newest("ex-labs", n), got) {
                    r.chip.ex.browse.got_labs(l);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 清單、卡片上點了一個範例：`low` 是在底下各級點的，`drill` 是要接著做到期的動手題
    fn ex_click(&mut self, x: Example, low: bool, drill: bool, cx: &mut Context<Self>) {
        self.chip.ex.low = low;
        self.chip.ex.drill = drill.then(|| x.id.clone());
        self.ex_fetch(x, None, cx);
    }

    /// 搜尋框改了：停 TYPE_MS 沒再打才搜
    fn ex_typed(&mut self, cx: &mut Context<Self>) {
        self.chip.ex.typed += 1;
        let n = self.chip.ex.typed;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(TYPE_MS))
                .await;
            let _ = this.update(cx, |r, cx| {
                let e = &mut r.chip.ex;
                if e.typed != n {
                    return;
                }
                let q = e.query.as_ref().map(|q| q.read(cx).value().to_string());
                let src = e.browse.source.clone();
                if e.browse.set(&q.unwrap_or_default(), src) {
                    r.ex_load_head(cx);
                }
            });
        })
        .detach();
    }

    /// 換來源篩選（None 是全部）
    fn ex_source(&mut self, source: Option<String>, cx: &mut Context<Self>) {
        let q = self.chip.ex.browse.q.clone();
        if self.chip.ex.browse.set(&q, source) {
            self.ex_load_head(cx);
        }
    }

    /// 開、關「只看有波形的」
    fn ex_wave(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.chip.ex.browse.set_wave(on) {
            self.ex_load_head(cx);
        }
    }

    /// 重新整理：同樣的搜尋、篩選整個重拿
    pub(super) fn ex_load(&mut self, cx: &mut Context<Self>) {
        if self.old.contains_key("examples") {
            self.chip.ex.browse.renew(); // 放著上次的：留著看
        } else {
            self.chip.ex.browse.reset();
        }
        self.ex_labs_changed();
        self.ex_load_head(cx);
    }

    /// 拿各級個數，再拿打開的那幾級的第一頁
    fn ex_load_head(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let b = &self.chip.ex.browse;
        let blank = b.sections.is_none();
        let last = (blank && b.q.is_empty() && b.source.is_none() && !b.wave).then(|| b.clone());
        if blank {
            self.old.remove("examples");
        }
        let n = self.wait("examples", cx);
        let e = &mut self.chip.ex;
        e.loading = true;
        (e.note, e.bad) = (None, None);
        let (gen, q) = (e.browse.gen, e.browse.head());
        cx.notify();
        cx.spawn(async move |this, cx| {
            if let Some(mut b) = last {
                let get = move |a: &Client| a.eda_examples_fill(&mut b).map(|()| b);
                late::show_last(&this, cx, &api, "examples", n, get, |r, b, _| {
                    r.chip.ex.browse = b;
                })
                .await;
            }
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.eda_examples_head(&q) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || gen != r.chip.ex.browse.gen {
                    return;
                }
                let e = &mut r.chip.ex;
                e.loading = false;
                match got {
                    Ok(p) => {
                        r.old.remove("examples");
                        for l in e.browse.got_head(gen, p) {
                            r.ex_page(l, cx);
                        }
                    }
                    // 讀不到記在 note（不然每次畫都再打一次），按「重新整理」再讀
                    Err(ApiError::Http(404)) => e.note = Some("後端還沒有範例清單".into()),
                    Err(err) => {
                        if !r.old_kept("examples", &err) {
                            r.chip.ex.note = Some(eda::error_text(&err).into());
                        }
                    }
                }
                // 測試用：NOOK_OPEN=chip:<範例 id> 讀到清單就打開那個範例；chip:file:<路徑> 開本機檔
                #[cfg(debug_assertions)]
                if let Some(id) = std::env::var("NOOK_OPEN")
                    .ok()
                    .and_then(|s| s.strip_prefix("chip:").map(str::to_owned))
                    .filter(|_| r.chip.ex.pick.is_none())
                {
                    // chip:file:<路徑>：開自己電腦上的檔（系統的開檔對話框測試點不到）
                    if let Some(p) = id.strip_prefix("file:") {
                        r.chip_open(p.into(), cx);
                    } else {
                        let x = Example {
                            id,
                            ..Example::default()
                        };
                        r.ex_open(x, None, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 拿某一級的下一頁（got_head、toggle、next 已經標好在拿）
    fn ex_page(&mut self, level: String, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let b = &self.chip.ex.browse;
        let (gen, (q, offset)) = (b.gen, b.page_query(&level));
        self.wait("ex-page", cx);
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.eda_examples_page(&q, offset, EX_PAGE) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                // 又拿過一次、那次先到了：這次的不用說，也不清掉那次的
                let b = &r.chip.ex.browse;
                let fresh = gen == b.gen && offset == b.page_query(&level).1;
                let page = match got {
                    Ok(p) => {
                        if fresh {
                            r.chip.ex.note = None;
                        }
                        Some(p)
                    }
                    Err(err) => {
                        if fresh {
                            r.chip.ex.note = Some(eda::error_text(&err).into());
                        }
                        None
                    }
                };
                r.chip.ex.browse.got_page(gen, &level, offset, page);
                cx.notify();
            });
        })
        .detach();
    }

    /// Natasha 的連結：開那個設計（名字照 [`Root::chip_at`] 給她的）的那個檔、亮那一行。
    /// 登記過的原始碼照設計名讀；其他（波形、版圖、沒登記的範例）從範例開：點開過的先找，
    /// 找不到用設計名搜清單、拿代號或設計名對得上的那個的完整內容
    pub(crate) fn chip_open_at(
        &mut self,
        design: String,
        file: String,
        at: Option<InChip>,
        cx: &mut Context<Self>,
    ) {
        // 就是開著的這個波形（或這個設計剛跑出來的那份）：指過去就好，不重讀
        if let Some(InChip::Wave(p)) = &at {
            let here = (self.chip.cur.as_ref())
                .filter(|_| {
                    self.chip_where()
                        .is_some_and(|w| w == (design.clone(), file.clone()))
                })
                .map(|d| d.path().to_path_buf());
            let ran = || {
                let p = self.chip.sim.waves.get(&design)?;
                (super::file_name(p) == file).then(|| p.clone())
            };
            if let Some(wave) = here.or_else(ran) {
                return self.chip_point(wave, p.clone(), cx);
            }
        }
        let ext = file.rsplit_once('.').map_or("", |(_, e)| e);
        let src = eda::SRC_EXTS.iter().any(|e| ext.eq_ignore_ascii_case(e));
        let hit =
            (self.chip.ex.full.values()).find_map(|x| x.file_of(&design, &file).map(|k| (x, k)));
        match hit {
            Some((x, k)) if x.design.is_none() || !src => {
                let mut x = x.clone();
                x.open = x.files[k].name.clone();
                self.ex_open(x, at, cx);
                return cx.notify();
            }
            _ if src => {
                let line = match at {
                    Some(InChip::Line(l)) => Some(l),
                    _ => None,
                };
                self.sim_src(design, file, line, cx);
                return cx.notify();
            }
            _ => {}
        }
        let Some(api) = self.api.clone() else { return };
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let (d, f) = (design.clone(), file.clone());
            let got = cx
                .background_executor()
                .spawn(async move {
                    let q = ExQuery {
                        q: design_query(&d).to_owned(),
                        ..ExQuery::default()
                    };
                    let page: ExPage = a.eda_examples_page(&q, 0, 20).ok()?;
                    let x =
                        (page.examples.into_iter()).find(|x| x.id == d || x.seen_name() == d)?;
                    let x = if x.is_summary() {
                        a.eda_example_detail(&x.id).ok()?
                    } else {
                        x
                    };
                    let k = x.file_of(&d, &f)?;
                    Some((x, k))
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                match got {
                    Some((mut x, k)) => {
                        x.open = x.files[k].name.clone();
                        r.ex_open(x, at, cx);
                    }
                    None => r.chip.note = Some(format!("範例裡沒有 {design} 的 {file}").into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 開範例的檔（連結、步驟、分頁）：先前「今天再考」沒下載成的不算了，不然會跳去動手題
    fn ex_open(&mut self, ex: Example, at: Option<InChip>, cx: &mut Context<Self>) {
        self.chip.ex.drill = None;
        self.ex_fetch(ex, at, cx);
    }

    /// 下載要開的檔到快取，好了用晶片頁開本機檔那條路打開 `open`；`at` 是打開後要指到的地方。
    /// 清單上的是摘要（沒有檔）：先拿完整內容
    fn ex_fetch(&mut self, ex: Example, at: Option<InChip>, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let ex = match self.chip.ex.full.get(&ex.id) {
            // 拿過的完整內容，照這次要開的檔
            Some(f) if ex.is_summary() => Example {
                open: if ex.open.is_empty() {
                    f.open.clone()
                } else {
                    ex.open
                },
                ..f.clone()
            },
            _ => ex,
        };
        if !ex.is_summary() {
            self.ex_pick_design(&ex, cx);
        }
        let id = ex.id.clone();
        self.last_step();
        let e = &mut self.chip.ex;
        e.pick = Some(id.clone());
        let Some(dir) = eda::dir() else {
            e.bad = Some((id, "找不到快取資料夾，存不了範例".into()));
            return cx.notify();
        };
        e.fetching = Some(id.clone());
        e.asked = Some((ex.clone(), at.clone()));
        let n = self.wait("ex-open", cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move {
                    let ex = if ex.is_summary() {
                        a.eda_example_detail(&ex.id)
                            .map_err(|e| eda::error_text(&e))?
                    } else {
                        ex
                    };
                    let p = a.eda_example(&ex, &dir)?;
                    Ok::<_, String>((ex, p))
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                // 再試一次之後，晚回來的那次丟掉
                if !r.newest("ex-open", n) {
                    return;
                }
                r.chip.ex.fetching = None;
                if !r.same_api(&api) {
                    return cx.notify();
                }
                match got {
                    Ok((ex, p)) => {
                        r.ex_pick_design(&ex, cx);
                        r.chip.titles.insert(p.clone(), ex.title.clone().into());
                        r.chip.ex.full.insert(id.clone(), ex);
                        r.chip.ex.shown.insert(p.clone(), id.clone());
                        if r.chip.ex.drill.take().is_some_and(|d| d == id) {
                            let again = r.chip.ex.browse.labs(&id).map(|l| l.again.clone());
                            if r.jr_again(&id, &again.unwrap_or_default(), cx) {
                                return;
                            }
                        }
                        r.chip.goto = at.map(|x| (p.clone(), x));
                        r.chip_open(p, cx);
                    }
                    Err(e) => r.chip.ex.bad = Some((id, e.into())),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 從「開過的」「返回」開回範例的檔：左邊清單點開的範例、選的設計跟著換
    pub(super) fn ex_follow(&mut self, path: &Path, cx: &mut Context<Self>) {
        let e = &mut self.chip.ex;
        // 已經開了別的：剛才沒下載成的那句不算了
        e.bad = None;
        let Some(id) = e.shown.get(path).filter(|id| e.pick.as_ref() != Some(id)) else {
            return;
        };
        let x = e.get(id).cloned();
        e.pick = Some(id.clone());
        if let Some(x) = x {
            self.ex_pick_design(&x, cx);
        }
    }

    /// 有設計的範例：模擬的鈕和紀錄接在範例底下，選這個設計
    fn ex_pick_design(&mut self, ex: &Example, cx: &mut Context<Self>) {
        if let Some(d) = ex.design.clone() {
            if self.chip.sim.pick.as_deref() != Some(d.as_str()) {
                self.sim_pick(d, cx);
            }
        }
    }

    /// 左欄那一塊
    pub(super) fn ex_view(&self, wide: bool, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let e = &self.chip.ex;
        // 右邊正用卡片列照順序學的（見 ex_cards：左邊沒有展開哪一級時）
        let carded = wide
            && self.chip.cur.is_none()
            && !self.chip.jr.open
            && !(e.browse.sections.iter().flatten()).any(|s| s.open && !s.items.is_empty());
        let small = |x: String| div().text_size(tx(12.)).text_color(rgb(t.muted)).child(x);
        // 開著檔、又不是在看範例時先收起來，左欄留給訊號和模擬
        let open = (e.open).unwrap_or(self.chip.cur.is_none() || e.pick.is_some());
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .pb(px(12.))
            .mb(px(8.))
            .border_b_1()
            .border_color(rgb(t.line));
        let fold = div()
            .id("ex-fold")
            .flex()
            .items_center()
            .gap(px(4.))
            .cursor_pointer()
            .child(
                Icon::new(if open {
                    Lucide::ChevronDown
                } else {
                    Lucide::ChevronRight
                })
                .size(px(14.))
                .text_color(rgb(t.muted)),
            )
            .child(div().font_weight(FontWeight::MEDIUM).child("範例"))
            .children((!open && e.browse.sections.is_some()).then(|| {
                div()
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child(format!("{} 個", e.browse.total()))
            }))
            .on_click(cx.listener(move |r, _, _, cx| {
                r.chip.ex.open = Some(!open);
                cx.notify();
            }));
        let s = &self.chip.sim;
        let busy = e.loading || s.loading;
        col = col.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(fold)
                .child(
                    Button::new("sim-reload")
                        .ghost()
                        .xsmall()
                        .icon(Lucide::RefreshCw)
                        .loading(busy)
                        .tooltip("重新讀範例、設計和模擬紀錄")
                        .disabled(busy || self.api.is_none())
                        .on_click(cx.listener(|r, _, _, cx| r.chip_reload(cx))),
                ),
        );
        // 模擬機狀態一行（收起來也看得到）、讀設計或送模擬的錯
        if self.api.is_some() {
            col = col
                .children(s.worker.as_ref().map(|w| {
                    div()
                        .text_size(tx(12.))
                        .text_color(rgb(if w.online { t.muted } else { t.warn }))
                        .child(w.text())
                }))
                // 上面範例清單在等時已經有一顆「再試一次」
                .children(
                    (s.loading && !e.loading && self.waits.late("designs")).then(|| {
                        div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(4.))
                            .child(small("設計清單比平常久，還在讀取…".into()))
                            .child(late::retry("designs", cx, Self::sim_load))
                    }),
                )
                .children(
                    s.note
                        .clone()
                        .map(|n| div().text_size(tx(13.)).text_color(rgb(t.warn)).child(n)),
                );
        }
        if !open {
            return col.into_any_element();
        }
        if self.api.is_none() {
            return col
                .child(small("登入後才能看範例".into()))
                .into_any_element();
        }
        if let Some(q) = &e.query {
            col = col.child(
                Input::new(q)
                    .small()
                    .cleanable(true)
                    .prefix(Icon::new(Lucide::Search).small()),
            );
        }
        col = col.children(self.ex_sources(t, cx));
        if self.old.contains_key("examples") {
            if let Some(say) = self.old_say("examples") {
                col = (col.child(small(say.to_string()))).child(late::retry(
                    "examples",
                    cx,
                    Self::ex_load,
                ));
            }
        } else if e.loading {
            col = col.child(match self.late("examples", t, cx, Self::ex_load) {
                Some(d) => d.into_any_element(),
                None => (ui::bones(6).pt(px(8.))).into_any_element(),
            });
        }
        // 沒打開的那個在清單上看得到就寫在它底下（見 ex_item），看不到才寫這裡
        let listed = |id: &str| {
            let open = (e.browse.sections.iter().flatten()).filter(|s| s.open);
            let mut all = open.flat_map(|s| &s.items).chain(e.browse.route());
            all.any(|x| x.id == id)
        };
        let bad = e.bad.as_ref().filter(|b| !listed(&b.0)).map(|b| &b.1);
        // 設計和範例斷在同一個原因：上面已經寫了，不寫兩次
        let note = (e.note.as_ref()).filter(|n| s.note.as_ref() != Some(n));
        col = col.children(
            (note.or(bad).cloned())
                .map(|n| div().text_size(tx(13.)).text_color(rgb(t.warn)).child(n)),
        );
        if e.note.is_some() && !e.loading && !self.old.contains_key("examples") {
            // 設計和範例同時失敗時，共用上面那行原因，兩份一起重拿。
            let retry = if e.note == s.note {
                Self::chip_reload
            } else {
                Self::ex_load
            };
            col = col.child(late::retry("examples", cx, retry));
        }
        let Some(sections) = &e.browse.sections else {
            return col.into_any_element();
        };
        if !e.loading && sections.iter().all(|s| s.count == 0) {
            col = col.child(small(if e.browse.q.is_empty() {
                "還沒有範例".into()
            } else {
                format!("找不到「{}」", e.browse.q)
            }));
        }
        // 照順序學放最前面，各級收在底下。右邊正用卡片列著同樣那幾個時，左邊不再列一次
        let route = e.browse.route();
        let side = self.cm_side(t, cx);
        if let (Some(d), false) = (side, carded) {
            // 有全圖：列同一段的課，開著的那個底下照樣有跑模型、比對、紀錄
            col = col.child(d);
            if let Some(x) = self.ex_picked() {
                col = col.child(self.ex_item(x, true, t, cx));
            }
            col = col.child(div().pt(px(8.)).child(small("全部範例".into())));
        } else if !route.is_empty() && !carded && !self.cm_takes() {
            col = col.child(self.ex_route_head("side", t, cx).pt(px(4.)));
            for x in route {
                col = col.child(self.ex_item(x, true, t, cx));
            }
            col = col.child(div().pt(px(8.)).child(small("全部範例".into())));
        } else if let Some(x) = (route.iter()).find(|x| e.pick.as_deref() == Some(x.id.as_str())) {
            // 開過的那個照樣留在左邊：跑模型、跟電路比對、跑過的紀錄都在它底下
            col = col.child(div().pt(px(4.)).child(small("剛才看的".into())));
            col = col.child(self.ex_item(x, true, t, cx));
            col = col.child(div().pt(px(8.)).child(small("全部範例".into())));
        }
        // 各級一段：標題寫個數、點了收合；沒有的級別不畫
        for (n, sec) in sections.iter().enumerate().filter(|(_, s)| s.count > 0) {
            let level = sec.level.clone();
            col = col.child(
                div()
                    .id(("ex-level", n))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .pt(px(4.))
                    .cursor_pointer()
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child(
                        Icon::new(if sec.open {
                            Lucide::ChevronDown
                        } else {
                            Lucide::ChevronRight
                        })
                        .size(px(12.)),
                    )
                    .child(format!("{}　{}", sec.level, sec.count))
                    .on_click(cx.listener(move |r, _, _, cx| {
                        if r.chip.ex.browse.toggle(&level) {
                            r.ex_page(level.clone(), cx);
                        }
                        cx.notify();
                    })),
            );
            if !sec.open {
                continue;
            }
            for x in &sec.items {
                col = col.child(self.ex_item(x, false, t, cx));
            }
            if sec.loading {
                let level = sec.level.clone();
                let again =
                    move |r: &mut Root, cx: &mut Context<Root>| r.ex_page(level.clone(), cx);
                col = col.child(
                    div()
                        .px(px(8.))
                        .child(match self.late("ex-page", t, cx, again) {
                            Some(d) => d.into_any_element(),
                            None => small("讀取中…".into()).into_any_element(),
                        }),
                );
            } else if sec.more() > 0 {
                let level = sec.level.clone();
                col = col.child(
                    div().px(px(4.)).child(
                        Button::new(("ex-more", n))
                            .ghost()
                            .xsmall()
                            .label(format!("再載入（還有 {} 個）", sec.more()))
                            .on_click(cx.listener(move |r, _, _, cx| {
                                if r.chip.ex.browse.next(&level).is_some() {
                                    r.ex_page(level.clone(), cx);
                                }
                                cx.notify();
                            })),
                    ),
                );
            }
        }
        col.into_any_element()
    }

    /// 來源篩選：全部、內建、各個收進來的設計集，後面寫個數（只有一個來源時不畫）；
    /// 旁邊「有波形 N」按了只看有波形的（一個都沒有時不畫）
    fn ex_sources(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let b = &self.chip.ex.browse;
        let pick = b.sources.len() >= 2 || b.source.is_some();
        let wave = b.waves > 0 || b.wave;
        if !pick && !wave {
            return None;
        }
        let all: usize = b.sources.iter().map(|(_, n)| n).sum();
        // 左欄窄，來源一多就折成好幾行：收成一顆選單
        let mut names = vec![format!("全部來源　{all}")];
        let mut keys = vec![None];
        for (set, n) in &b.sources {
            names.push(format!("{}　{n}", eda::source_label(set)));
            keys.push(Some(set.clone()));
        }
        let on = keys.iter().position(|k| *k == b.source).unwrap_or(0);
        let root = cx.entity();
        let menu = pick.then(|| {
            ui::pick_menu(
                "ex-src",
                Lucide::ListFilter,
                "只看哪個來源",
                names,
                on,
                move |i, _, cx| {
                    let set = keys.get(i).cloned().flatten();
                    root.update(cx, |r, cx| r.ex_source(set, cx));
                },
                t,
            )
        });
        let only = b.wave;
        let chip = wave.then(|| {
            ui::chip("ex-wave", format!("有波形 {}", b.waves), only, t)
                .tooltip(if only {
                    "按了看全部"
                } else {
                    "只看有波形的"
                })
                .on_click(cx.listener(move |r, _, _, cx| r.ex_wave(!only, cx)))
        });
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(4.))
                .when(pick, |d| d.ml(px(-8.)))
                .children(menu)
                .children(chip)
                .into_any_element(),
        )
    }

    /// 還沒開檔時右邊那一大塊，一個一張卡，看得到在講什麼：左邊有展開哪一級就列那幾級，
    /// 都收著就列照順序學的（學完會什麼）；沒有範例可列回 None
    pub(super) fn ex_cards(
        &self,
        w: f32,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let e = &self.chip.ex;
        let sections = e.browse.sections.as_ref()?;
        let mut open = (sections.iter())
            .filter(|s| s.open && !s.items.is_empty())
            .peekable();
        let route = e.browse.route();
        if open.peek().is_none() {
            if let Some(page) = self.cm_page(w, t, cx) {
                return Some(page);
            }
            if route.is_empty() {
                return None;
            }
        }
        let busy = e.fetching.is_some() || self.chip.loading;
        let cols = ((w / 280.) as u16).clamp(1, 4);
        let muted = |s: String| div().text_size(tx(13.)).text_color(rgb(t.muted)).child(s);
        let level = |head: gpui_kit::Div, items: &[Example], cx: &mut Context<Self>| {
            let cards = items.iter().map(|x| {
                let x0 = x.clone();
                let low = x.path.is_none();
                let (title, say) = match &x.path {
                    Some(p) => (format!("{}　{}", p.no, x.title), &p.goal),
                    None => (x.title.clone(), &x.story),
                };
                ui::card(t)
                    .id(SharedString::from(format!("ex-card-{}", x.id)))
                    .min_w_0()
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(title),
                            )
                            .children(x.has_wave().then(|| self.ex_wave_mark(t))),
                    )
                    .children((!say.is_empty()).then(|| muted(say.clone()).line_clamp(3)))
                    .children((!low).then(|| self.ex_labs(x, true, t, cx)).flatten())
                    .when(e.fetching.as_ref() == Some(&x.id), |d| {
                        d.child(self.ex_waiting(t, cx))
                    })
                    .children(self.ex_bad(&x.id, true, t, cx))
                    .when(!busy, |d| {
                        d.cursor_pointer()
                            .hover(|d| d.shadow(ui::card_hover(t)))
                            .on_click(cx.listener(move |r, _, _, cx| {
                                r.ex_click(x0.clone(), low, false, cx)
                            }))
                    })
            });
            let cards = cards.collect::<Vec<_>>();
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(head)
                .child(div().grid().grid_cols(cols).gap(px(12.)).children(cards))
        };
        let mut list = open
            .map(|s| level(muted(s.level.clone()), &s.items, cx))
            .collect::<Vec<_>>();
        if list.is_empty() {
            let head = self.ex_route_head("cards", t, cx);
            list.push(level(head, route, cx));
        }
        Some(
            div()
                .id("ex-cards")
                .h_full()
                .overflow_y_scroll()
                // 卡片外面那圈細邊畫在框外，左右讓一點才不會被切掉
                .mx(px(-4.))
                .px(px(4.))
                .pt(px(1.))
                .pb(px(24.))
                .flex()
                .flex_col()
                .gap(px(24.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(ui::heading("挑一個範例開始"))
                        .child(muted(
                            "也可以按左上「開檔」看自己的：波形 .vcd、.fst、.ghw（上限 256MB），版圖 .gds（上限 1GB），電路圖 .sch（xschem），原始碼 .v、.sv".into(),
                        )),
                )
                .children(list)
                .into_any_element(),
        )
    }

    /// 「照順序學」那行：做到第幾個，右邊換數位、電路（只有一條時不畫）
    fn ex_route_head(&self, at: &str, t: &Tokens, cx: &mut Context<Self>) -> gpui_kit::Div {
        let b = &self.chip.ex.browse;
        let now = b.track();
        let tabs = b.tracks().into_iter().map(|(k, _)| {
            ui::tab(
                SharedString::from(format!("ex-track-{at}-{}", k.name())),
                k.name(),
                k == now,
                t,
            )
            .on_click(cx.listener(move |r, _, _, cx| {
                if r.chip.ex.browse.set_track(k) {
                    cx.notify();
                }
            }))
        });
        let tabs = tabs.collect::<Vec<_>>();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .text_size(tx(if at == "side" { 12. } else { 13. }))
            .text_color(rgb(t.muted))
            .child(b.route_title())
            .children((!tabs.is_empty()).then(|| ui::well(t).children(tabs)))
    }

    /// 用代號開一個範例（Wiki 頁的「動手試」）；不在清單上的也開得了
    pub(crate) fn chip_try(&mut self, id: &str, cx: &mut Context<Self>) {
        self.chip_lesson(id, false, cx);
    }

    /// 全圖上的一課；`drill` 是「今天再考」，打開直接到那一題
    pub(super) fn chip_lesson(&mut self, id: &str, drill: bool, cx: &mut Context<Self>) {
        let x = self.chip.ex.get(id).cloned();
        let x = x.unwrap_or_else(|| Example {
            id: id.to_owned(),
            ..Default::default()
        });
        self.ex_click(x, false, drill, cx);
    }

    /// 照剛才那樣再開一次（「今天再考」的也還是開那一題）
    fn ex_again(&mut self, cx: &mut Context<Self>) {
        if let Some((x, at)) = self.chip.ex.asked.clone() {
            self.ex_fetch(x, at, cx);
        }
    }

    /// 這個範例沒打開：原因和「再試一次」。`card` 是右邊的卡片，不然是左欄那一排底下
    fn ex_bad(
        &self,
        id: &str,
        card: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::Div> {
        let (_, why) = self.chip.ex.bad.as_ref().filter(|b| b.0 == id)?;
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .text_size(tx(12.))
                .child(div().text_color(rgb(t.warn)).child(why.clone()))
                .child(Self::ex_retry(format!("ex-bad-{card}-{id}"), cx)),
        )
    }

    fn ex_retry(key: String, cx: &mut Context<Self>) -> Button {
        Button::new(SharedString::from(key))
            .xsmall()
            .label("再試一次")
            .on_click(cx.listener(|r, _, _, cx| {
                cx.stop_propagation();
                r.ex_again(cx)
            }))
    }

    /// 開著的範例有另一步還在下載：分頁列右邊寫的
    pub(super) fn ex_doing(
        &self,
        path: &Path,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let x = self.ex_here(path)?;
        (self.chip.ex.fetching.as_ref() == Some(&x.id)).then(|| self.ex_waiting(t, cx))
    }

    /// 開著的範例剛才那一步沒下載成：分頁列右邊寫一行，太長的截掉，停在上面看全文
    pub(super) fn ex_failed(
        &self,
        path: &Path,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let x = self.ex_here(path)?;
        let (_, why) = self.chip.ex.bad.as_ref().filter(|b| b.0 == x.id)?;
        Some(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(6.))
                .child(super::tabs::one_line(why.clone(), true, t))
                .child(Self::ex_retry("ex-failed-again".into(), cx).flex_none())
                .into_any_element(),
        )
    }

    /// 正在下載的那個底下那行：等太久就說、給「再試一次」
    fn ex_waiting(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        match self.late("ex-open", t, cx, Self::ex_again) {
            Some(d) => d.into_any_element(),
            None => div()
                .text_size(tx(12.))
                .text_color(rgb(t.muted))
                .child("下載中…")
                .into_any_element(),
        }
    }

    /// 照順序學的一個做到哪：全對打勾、接著學哪個、做對幾題；到期的「今天再考」點了直接開那一題。
    /// `card` 是右邊的卡片（寫得下整句），不然是左欄那一列的最右邊
    fn ex_labs(
        &self,
        x: &Example,
        card: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let e = &self.chip.ex;
        let l = e.browse.labs(&x.id)?;
        let next = (e.browse.next_up()).and_then(|(id, say)| (id == x.id).then_some(say));
        let busy = e.fetching.is_some() || self.chip.loading;
        let again = l.say_again().map(|say| {
            let x = x.clone();
            Button::new(SharedString::from(format!("ex-again-{card}-{}", x.id)))
                .link()
                .xsmall()
                .label(say)
                .disabled(busy)
                .on_click(cx.listener(move |r, _, _, cx| {
                    cx.stop_propagation();
                    r.ex_click(x.clone(), false, true, cx)
                }))
        });
        // 左欄窄：只寫做到一半的
        let half = next.is_none() && !l.done() && again.is_none() && l.right > 0;
        let say = (card || half).then(|| l.say());
        let row = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .text_size(tx(12.))
            .text_color(rgb(t.muted))
            .children(
                l.done()
                    .then(|| Icon::new(Lucide::Check).size(px(14.)).text_color(rgb(t.ok))),
            )
            .children(next.map(|s| {
                div()
                    .text_color(rgb(t.accent))
                    .font_weight(FontWeight::MEDIUM)
                    .child(s)
            }))
            .children(say)
            .children(again);
        Some(row.into_any_element())
    }

    /// 有波形的範例標題後面那個小圖示
    fn ex_wave_mark(&self, t: &Tokens) -> AnyElement {
        div()
            .id("ex-wave-mark")
            .flex_none()
            .pt(px(2.))
            .child(
                Icon::new(Lucide::AudioLines)
                    .size(px(12.))
                    .text_color(rgb(t.muted)),
            )
            .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("有波形").build(w, cx))
            .into_any_element()
    }

    /// 一個範例：標題一列；下載中底下寫一行（說明在「說明」分頁，見 ex_card）
    fn ex_item(&self, x: &Example, route: bool, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let e = &self.chip.ex;
        // 路線和底下那級都列到時只展開一份，在點的那邊
        let here = |l: &[Example]| l.iter().any(|p| p.id == x.id);
        let on = e.pick.as_deref() == Some(x.id.as_str())
            && if route {
                let sections = e.browse.sections.iter().flatten();
                !e.low || !sections.filter(|s| s.open).any(|s| here(&s.items))
            } else {
                e.low || !here(e.browse.route())
            };
        let title = match x.path.as_ref().filter(|_| route) {
            Some(p) => format!("{}　{}", p.no, x.title),
            None => x.title.clone(),
        };
        // 點開的那個用完整內容（五步要檔名）
        let x = if on { e.get(&x.id).unwrap_or(x) } else { x };
        let busy = e.fetching.is_some() || self.chip.loading;
        let (x0, x1) = (x.clone(), x.clone());
        let row = div()
            .id(SharedString::from(format!("chip-example-{route}-{}", x.id)))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(6.))
            // 放不下就換行：代號寫在名稱後面，切掉就分不出是哪一個
            .w_full()
            .text_size(tx(13.))
            .map(|d| {
                if on {
                    d.bg(rgb(t.sel)).font_weight(FontWeight::MEDIUM)
                } else {
                    d.hover(|d| d.bg(rgb(t.hover)))
                }
            })
            .when(!busy, |d| {
                d.cursor_pointer().on_click(
                    cx.listener(move |r, _, _, cx| r.ex_click(x0.clone(), !route, false, cx)),
                )
            })
            .flex()
            .items_start()
            .gap(px(6.))
            .child(div().flex_1().min_w_0().child(title))
            .children(x.has_wave().then(|| self.ex_wave_mark(t)))
            .children(route.then(|| self.ex_labs(&x1, false, t, cx)).flatten());
        let fetching = on && e.fetching.as_deref() == Some(x.id.as_str());
        if !on && !fetching {
            return row.into_any_element();
        }
        let small = |s: String| {
            div()
                .px(px(8.))
                .text_size(tx(12.))
                .text_color(rgb(t.muted))
                .child(s)
        };
        let mut col = div().flex().flex_col().gap(px(4.)).child(row);
        if fetching {
            col = col.child(div().px(px(8.)).child(self.ex_waiting(t, cx)));
        }
        col = col.children(self.ex_bad(&x.id, false, t, cx).map(|d| d.px(px(8.))));
        if !on {
            return col.into_any_element();
        }
        // 完整內容還沒拿到：不知道有哪幾步，列出來會說成「這個範例還沒有」
        if x.is_summary() {
            let col = col.rounded(px(8.)).pb(px(8.)).bg(rgb(t.sel));
            return col.into_any_element();
        }
        // 外面收來的範例：點開時寫出處（內建的不寫，說明卡有）
        if !matches!(x.source_set.as_str(), "" | "builtin") {
            col = col.child(small(format!("出處：{}", x.credit().line())));
        }
        // 晶片頁現在開的是這個範例的哪個檔
        let here = (self.chip.cur.as_ref().map(|c| c.path()))
            .filter(|p| e.shown.get(*p) == Some(&x.id))
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned());
        let steps = x.shown_steps();
        let buttons = steps.iter().enumerate().map(|(n, st)| {
            let label = format!("{} {}", n + 1, st.label);
            let cur = st
                .file
                .is_some_and(|f| Some(&x.files[f].name) == here.as_ref());
            let b = ui::chip(
                SharedString::from(format!("ex-step-{}-{}", x.id, st.key)),
                label,
                cur,
                t,
            )
            // 能點的深字，灰的就是這個範例沒有
            .when(st.file.is_some() || st.run.is_some(), |b| {
                b.text_color(rgb(t.fg))
            });
            match (st.file.and_then(|f| x.with_open(f)), st.run) {
                (Some(go), _) => b
                    .tooltip(go.open.clone())
                    .disabled(busy)
                    .on_click(cx.listener(move |r, _, _, cx| r.ex_open(go.clone(), None, cx))),
                // 沒檔、要 Yosys 合成才有的電路圖：合成過就直接開
                (None, Some("yosys")) => {
                    let d = x.design.clone().unwrap_or_default();
                    b.tooltip("Yosys 合成的電路圖；還沒跑過就先跑，好了自己打開")
                        .disabled(busy || self.chip.sim.starting || self.chip.sim.pick != x.design)
                        .on_click(cx.listener(move |r, _, _, cx| r.sim_sch(d.clone(), None, cx)))
                }
                // 其他送模擬機跑的，結果在底下的紀錄
                (None, Some(flow)) => b
                    .tooltip("送模擬機跑，結果在底下的紀錄")
                    .disabled(self.chip.sim.starting || self.chip.sim.pick != x.design)
                    .on_click(cx.listener(move |r, _, _, cx| r.sim_start(flow, cx))),
                (None, None) => b.disabled(true).tooltip(st.why.clone()),
            }
        });
        col = col.child(
            div()
                .px(px(4.))
                .flex()
                .flex_wrap()
                .gap(px(2.))
                .children(buttons),
        );
        // 缺的寫原因（灰掉的鈕滑過去也有）
        for st in steps.iter().filter(|s| s.file.is_none() && s.run.is_none()) {
            col = col.child(small(format!("{}：{}", st.label, st.why)));
        }
        if let Some(d) = x.design.clone() {
            col = if self.chip.sim.pick.as_deref() == Some(d.as_str()) {
                col.child(self.sim_picked(false, t, cx))
            } else {
                // 中間在「我的設計」選了別的：按一下換回這個範例的設計
                col.child(
                    div().px(px(8.)).child(
                        Button::new(SharedString::from(format!("ex-sim-{}", x.id)))
                            .small()
                            .icon(Lucide::Play)
                            .label("模擬")
                            .on_click(cx.listener(move |r, _, _, cx| r.sim_pick(d.clone(), cx))),
                    ),
                )
            };
        }
        div()
            .rounded(px(8.))
            .pb(px(8.))
            .bg(rgb(t.sel))
            .child(col)
            .into_any_element()
    }

    /// 畫面右邊的範例說明：比喻、看哪裡、術語、「跑模擬」；晶片頁開的是這個範例的檔才放
    /// 晶片頁現在開的檔是哪個範例：從範例開的照 shown；從模擬紀錄開的波形，照它的設計：
    /// 設計自己有說明（#698，寫的就是這個設計的波形）先用它，沒寫的那幾段拿同設計的範例補
    pub(super) fn ex_here(&self, path: &Path) -> Option<Cow<'_, Example>> {
        let e = &self.chip.ex;
        if let Some(id) = e.shown.get(path) {
            return e.get(id).map(Cow::Borrowed);
        }
        let design = self.sim_design_of_wave(path)?;
        let ex = self.ex_of_design(design);
        let Some(g) = self.sim_design(design) else {
            return ex.map(Cow::Borrowed);
        };
        let mine = |s: &Option<String>| {
            s.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        if mine(&g.story).is_none() && mine(&g.look_at).is_none() && g.concepts.is_empty() {
            return ex.map(Cow::Borrowed);
        }
        let mut x = ex.cloned().unwrap_or_else(|| Example {
            id: design.to_owned(),
            title: design.to_owned(),
            design: Some(design.to_owned()),
            ..Example::default()
        });
        x.story = mine(&g.story).unwrap_or(x.story);
        x.look_at = mine(&g.look_at).unwrap_or(x.look_at);
        if !g.concepts.is_empty() {
            x.concepts = g.concepts.clone();
        }
        Some(Cow::Owned(x))
    }

    /// 範例用到的設計名（這些在範例底下跑，不放「我的設計」）
    pub(super) fn ex_designs(&self) -> Vec<&str> {
        (self.chip.ex.known())
            .filter_map(|x| x.design.as_deref())
            .collect()
    }

    /// 開著範例的檔時，這個範例有檔的每一步，照五步的順序（分頁列用）；不是從範例開的給空的
    pub(super) fn ex_step_tabs(&self, path: &Path) -> Vec<(SharedString, Tab)> {
        let Some(x) = self.ex_of(path) else {
            return Vec::new();
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        // 合成的電路圖不是範例的檔：開著它的時候，其他步照範例先開的那個檔列
        let net = name == eda::NETLIST;
        let of = if net { x.first_name() } else { &name };
        // 範例自己有電路圖檔的，合成的那張另外叫「合成」
        let drawn = x.steps().iter().find(|s| s.key == "circuit").cloned();
        let circuit = match drawn {
            Some(s) if net && s.file.is_some() => Some(("合成".into(), Tab::Main)),
            Some(s) if s.file.is_none() && s.run == Some("yosys") => (x.design.clone()).map(|d| {
                let tab = if net { Tab::Main } else { Tab::Circuit(d) };
                ("電路圖".into(), tab)
            }),
            _ => net.then(|| ("電路圖".into(), Tab::Main)),
        };
        let steps = x.file_steps(of);
        let at = (steps.iter().position(|s| s.0 == "layout")).unwrap_or(steps.len());
        let mut v: Vec<_> = (steps.into_iter())
            .map(|(key, f, on)| (key, f, on && !net))
            .filter_map(|(key, f, on)| {
                let label = match key {
                    "rtl" => "原始碼",
                    _ => eda::STEPS.iter().find(|s| s.0 == key)?.1,
                };
                let tab = if on {
                    Tab::Main
                } else {
                    Tab::Step(x.id.clone(), f)
                };
                Some((label.into(), tab))
            })
            .collect();
        if let Some(c) = circuit.filter(|_| !v.is_empty()) {
            v.insert(at.min(v.len()), c);
        }
        v
    }

    /// 跟開著的檔同一步的其他檔（見 [`Example::beside`]）：名字、點了去哪、是不是現在這個
    pub(super) fn ex_beside(&self, path: &Path) -> Vec<(SharedString, Tab, bool)> {
        let Some(x) = self.ex_of(path) else {
            return Vec::new();
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        (x.beside(&name).into_iter())
            .map(|(i, label, on)| (label.into(), Tab::Step(x.id.clone(), i), on))
            .collect()
    }

    /// 開這個範例的第 `file` 個檔（分頁列點過來）
    pub(super) fn ex_open_file(&mut self, id: &str, file: usize, cx: &mut Context<Self>) {
        if let Some(x) = self.chip.ex.get(id).and_then(|x| x.with_open(file)) {
            self.ex_open(x, None, cx);
        }
    }

    /// 同上，打開後亮第 `line` 行（電路圖點元件過來）
    pub(super) fn ex_open_line(
        &mut self,
        id: &str,
        file: usize,
        line: usize,
        cx: &mut Context<Self>,
    ) {
        if let Some(x) = self.chip.ex.get(id).and_then(|x| x.with_open(file)) {
            self.ex_open(x, Some(InChip::Line(line)), cx);
        }
    }

    /// 現在這個檔有沒有範例說明（有才出「說明」分頁）
    pub(super) fn ex_card_for(&self, path: &Path) -> bool {
        self.ex_here(path).is_some()
    }

    /// 範例說明卡：這個設計在做什麼、看哪裡、名詞、跑模擬
    pub(super) fn ex_card(
        &self,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::Stateful<gpui_kit::Div>> {
        let path = self.chip.cur.as_ref()?.path();
        let x = self.ex_here(path)?;
        let s = &self.chip.sim;
        let run = x.design.clone().map(|design| {
            // 送出後做到哪寫在鈕底下：這時左欄看不到
            let mine = s.pick.as_ref() == Some(&design);
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(4.))
                .child(
                    Button::new(SharedString::from(format!("chip-example-run-{}", x.id)))
                        .small()
                        .label("跑模擬")
                        .loading(s.starting)
                        .tooltip("用 Icarus 跑這個設計，跑好就打開波形")
                        .on_click(cx.listener(move |r, _, _, cx| r.sim_try(design.clone(), cx))),
                )
                .children(
                    s.note
                        .clone()
                        .filter(|_| mine)
                        .map(|n| div().text_size(tx(13.)).text_color(rgb(t.warn)).child(n)),
                )
                .children((s.runs.first().filter(|_| mine)).map(|r| {
                    let full = !self.sim_beside(&r.design);
                    div().w_full().child(self.sim_run(r, full, t, cx))
                }))
        });
        Some(
            explain(
                "chip-example-panel",
                x.title.clone(),
                "回到主畫面",
                t,
                cx,
                |r| r.chip.about = false,
            )
            .when(!x.story.trim().is_empty(), |d| d.child(para(&x.story)))
            .when(!x.look_at.trim().is_empty(), |d| {
                d.child(part(self.play_look(), &x.look_at, t))
            })
            .children(x.deep().map(|deep| {
                let to = deep.clone();
                div().flex().child(
                    Button::new("ex-deep")
                        .small()
                        .icon(Lucide::BookOpen)
                        .label(deep.say())
                        .on_click(cx.listener(move |r, _, _, cx| {
                            r.open_wiki_at(to.slug.clone(), to.anchor.clone(), cx);
                            r.go(crate::Section::Wiki, cx);
                        })),
                )
            }))
            .when(!x.concepts.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(tx(12.))
                                .text_color(rgb(t.muted))
                                .child("名詞"),
                        )
                        .children(x.concepts.iter().map(|c| {
                            div()
                                .text_size(tx(13.))
                                .line_height(tx(21.))
                                .child(div().font_weight(FontWeight::MEDIUM).child(c.term.clone()))
                                .child(c.text.clone())
                        })),
                )
            })
            .child(credit(&x.id, x.credit(), t, cx))
            .children(run),
        )
    }
}

/// 說明卡的「出處」：來源 · 作者 · 授權，原網址點了用瀏覽器開
fn credit(id: &str, c: eda::Credit, t: &Tokens, cx: &mut Context<Root>) -> gpui_kit::Div {
    let line = c.line();
    let link = c.url.map(|url| {
        div()
            .id(SharedString::from(format!("chip-example-src-{id}")))
            .text_size(tx(12.))
            .text_color(rgb(t.accent))
            .truncate()
            .cursor_pointer()
            .hover(|d| d.underline())
            .on_click(cx.listener({
                let url = url.clone();
                move |_, _, _, cx| cx.open_url(&url)
            }))
            .child(url)
    });
    part("出處", &line, t).children(link)
}

/// 說明卡裡的一段
pub(super) fn para(s: &str) -> gpui_kit::Div {
    div()
        .text_size(tx(13.))
        .line_height(tx(21.))
        .child(crate::said::said(s))
}

/// 說明卡裡有小標的一段
pub(super) fn part(l: &str, s: &str, t: &Tokens) -> gpui_kit::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .text_size(tx(12.))
                .text_color(rgb(t.muted))
                .child(l.to_owned()),
        )
        .child(para(s))
}

/// 畫面右邊的說明卡（範例說明、怎麼看波形）：標題和 ✕，內容由呼叫的接在後面
pub(super) fn explain(
    id: &'static str,
    title: impl Into<SharedString>,
    close_tip: &'static str,
    t: &Tokens,
    cx: &mut Context<Root>,
    close: impl Fn(&mut Root) + 'static,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    div()
        .id(id)
        .flex_none()
        .w(px(300.))
        .max_h_full()
        .ml(px(16.))
        .p(px(16.))
        .rounded(px(ui::CARD_R))
        .bg(rgb(t.card))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(tx(15.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(title.into()),
                )
                .child(
                    Button::new(SharedString::from(format!("{id}-close")))
                        .ghost()
                        .small()
                        .icon(Lucide::X)
                        .tooltip(close_tip)
                        .on_click(cx.listener(move |r, _, _, cx| {
                            close(r);
                            cx.notify();
                        })),
                ),
        )
}
