//! 晶片頁左欄的「模擬」（#680，字和規則在 nook_core::eda）：家裡 worker 回報的設計清單、worker 狀態，
//! 選一個設計送 Icarus／Verilator，列這個設計最近的 runs；在跑的可以取消，完成的下載波形用晶片頁同一條路打開，
//! 每筆都能展開主控台看 log：在跑的跟著輪詢用 `?since=` 一段一段接（#719 第二段），指到原始碼的那行點了跳過去。
//! 選的設計底下列原始碼檔，點了打開（chip/src.rs）。有在排隊、在跑的才每 4 秒重讀，離開晶片頁就停（回來畫的時候再排）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable};
use gpui_kit::{div, prelude::*, rgb, AnyElement, Context, FontWeight, ScrollHandle, SharedString};
use nook_core::api::ApiError;
use nook_core::eda::{
    self, Compare, Design, DesignFile, LiveLog, Rtl, Run, Synth, ViewTime, WaveSave, Worker,
};
use nook_core::spot::InChip;

use crate::split::SIM_LOG;
use crate::theme::{px, tx, unpx, Tokens};
use crate::{Root, Section};

#[derive(Default)]
pub(crate) struct Sim {
    /// None：還沒讀（畫晶片頁時讀一次）
    designs: Option<Vec<Design>>,
    pub(super) loading: bool,
    pub(super) worker: Option<Worker>,
    pub(super) pick: Option<String>,
    /// 選的設計最近的，新的在前
    pub(super) runs: Vec<Run>,
    /// 4 秒後重讀的那次排好了（不排第二條）
    armed: bool,
    /// 展開主控台的那筆
    log: Option<Console>,
    /// 原始碼、示波器的快取檔 → (設計, 檔案路徑)：原始碼頁左邊列同設計的檔、標題用
    src_of: HashMap<PathBuf, (String, String)>,
    /// 正在讀原始碼（連點不重送）
    opening: bool,
    /// 設計 → 這次打開過的最新波形（原始碼點訊號名到這裡找）
    pub(super) waves: HashMap<String, PathBuf>,
    /// 每開一次主控台加一：收起又打開同一筆時，舊的那次讀回來不接上去
    gen: u64,
    /// 正在下載的那筆（run id）；在等合成電路圖的是設計名
    fetching: Option<String>,
    /// `fetching` 是在等 Yosys 合成（可能好幾十秒），不是下載
    synthing: bool,
    /// `fetching`、`follow` 是開著哪個檔時按的：換到別的檔，分頁列就不寫「準備中」「在跑」
    fetch_at: Option<PathBuf>,
    /// `note` 是開著哪個檔時寫的：換了檔，分頁列就不再寫它
    note_at: Option<PathBuf>,
    /// 送出模擬、還沒回：連按不再送一筆（worker 只排得下 5 個）
    pub(super) starting: bool,
    /// 這次在這裡送的那筆：跑完自動打開波形、失敗自動展開 log
    follow: Option<String>,
    /// 按跑模擬時在同一個檔的哪個分頁：換去說明、改數值、動手題，跑完就不帶他離開
    follow_tab: Option<super::tabs::Tab>,
    /// 歷史全部列出（不然只列最近幾筆）
    more: bool,
    pub(super) note: Option<SharedString>,
    /// 設計 → 後端存的視圖（下載波形時一起讀、存了換新的）：開這個設計的波形時套上
    views: HashMap<String, WaveSave>,
    /// 存視圖送出去還沒回（連按不重送）
    pub(super) saving: bool,
    /// 設計 → 後端解析的訊號宣告／驅動行（讀原始碼時一起拿）
    rtl: HashMap<String, Rtl>,
    /// 上次「跳到驅動」跳的是哪條訊號的第幾個：同一條再按換下一行
    trace: Option<(String, usize)>,
}

impl Sim {
    /// 送了一筆，跑完要自動打開；或正在下載、等合成
    pub(super) fn waits(&self) -> bool {
        self.starting || self.follow.is_some() || self.fetching.is_some()
    }

    #[cfg(test)]
    pub(super) fn wait(&mut self, on: bool) {
        self.starting = on;
    }

    /// 正在下載一筆：先不開別筆。在等合成的不算：別的紀錄照樣打得開，開了就不等它
    fn busy(&self) -> bool {
        self.fetching.is_some() && !self.synthing
    }
}

/// 歷史先列幾筆
const RECENT: usize = 3;
/// 打開波形、示波器等太久時鈕上寫的
const AGAIN: &str = "比平常久，再試一次";
/// 主控台只畫最後幾行（整份 64K 字都在，畫太多行會慢）
const CONSOLE_LINES: usize = 400;
/// 選的設計底下先列幾個原始碼檔
const SRC_SHOWN: usize = 8;

struct Console {
    id: String,
    gen: u64,
    log: LiveLog,
    /// 上次讀的時候那筆還在跑：輪詢時再接下一段（結束後再讀一次拿整份）
    live: bool,
    /// 有一次在讀（不疊第二次）
    busy: bool,
    /// 讀不到的原因
    err: Option<String>,
    scroll: ScrollHandle,
    /// Yosys 跑完的元件統計（詳情才有）
    synth: Option<Synth>,
    /// SystemC 和 Verilog 比出來的（詳情才有）
    compare: Option<Compare>,
}

impl Root {
    /// 每次畫晶片頁：還沒讀設計就讀；有在排隊、在跑的，或模擬機還說在忙，就排下一次重讀
    /// （模擬機回報閒置比那筆變完成晚一點，不再讀的話會一直停在「正在跑」）
    pub(super) fn sim_prepare(&mut self, cx: &mut Context<Self>) {
        let s = &self.chip.sim;
        if s.designs.is_none() && !s.loading && self.api.is_some() {
            self.sim_load(cx);
        }
        let s = &mut self.chip.sim;
        let busy = s.worker.as_ref().is_some_and(|w| w.busy);
        if s.armed || !(busy || s.runs.iter().any(Run::active)) {
            return;
        }
        s.armed = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(eda::POLL_SECS))
                .await;
            let _ = this.update(cx, |r, cx| {
                r.chip.sim.armed = false;
                // 離開晶片頁就停；回來畫的時候 sim_prepare 再排
                // 沒選設計就讀不了那個設計的紀錄：改讀設計清單，模擬機的忙／閒一樣會更新
                if r.section == Section::Chip {
                    if r.chip.sim.pick.is_some() {
                        r.sim_runs(cx);
                    } else if !r.chip.sim.loading {
                        // 上一次還沒回來就等它：再拿一次會把它作廢，後端比輪詢慢時永遠沒有結果
                        r.sim_load(cx);
                    }
                }
            });
        })
        .detach();
    }

    fn sim_note(&mut self, e: String, cx: &mut Context<Self>) {
        self.chip.sim.note = Some(e.into());
        self.chip.sim.note_at = self.chip.cur.as_ref().map(|d| d.path().to_owned());
        cx.notify();
    }

    /// 設計清單和 worker 狀態
    pub(super) fn sim_load(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let n = self.wait("designs", cx);
        self.chip.sim.loading = true;
        self.chip.sim.note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.eda_designs() })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || !r.newest("designs", n) {
                    return;
                }
                let s = &mut r.chip.sim;
                s.loading = false;
                match got {
                    Ok(d) => {
                        s.worker = Some(d.worker);
                        s.designs = Some(d.designs);
                        #[cfg(debug_assertions)]
                        if let Some((n, _)) = debug_sim().filter(|(n, _)| {
                            s.pick.is_none() && s.designs.iter().flatten().any(|g| g.name == *n)
                        }) {
                            r.sim_pick(n, cx);
                        }
                    }
                    // 讀不到也當讀過（不然每次畫都再打一次），按「重新整理」再讀
                    Err(e) => {
                        s.designs = Some(Vec::new());
                        s.note = Some(eda::error_text(&e).into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn sim_pick(&mut self, name: String, cx: &mut Context<Self>) {
        let s = &mut self.chip.sim;
        s.pick = Some(name);
        s.runs.clear();
        s.log = None;
        s.note = None;
        s.follow = None;
        s.more = false;
        self.sim_runs(cx);
    }

    /// 範例的「跑模擬」：選這個設計、送 Icarus；送出去的那筆在跑就會輪詢，順便讀回這個設計其他的 runs
    pub(super) fn sim_try(&mut self, design: String, cx: &mut Context<Self>) {
        let s = &mut self.chip.sim;
        if s.starting {
            return;
        }
        s.pick = Some(design);
        s.runs.clear();
        s.log = None;
        s.note = None;
        s.more = false;
        self.sim_start("icarus", cx);
    }

    /// 選的設計最近的 runs（順便更新 worker 狀態）
    pub(super) fn sim_runs(&mut self, cx: &mut Context<Self>) {
        let (Some(api), Some(name)) = (self.api.clone(), self.chip.sim.pick.clone()) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let (a, n) = (api.clone(), name.clone());
            let got = cx
                .background_executor()
                .spawn(async move { a.eda_runs(&n) })
                .await;
            let _ = this.update(cx, |r, cx| {
                // 中間換了設計、換了帳號：丟掉
                if !r.same_api(&api) || r.chip.sim.pick.as_deref() != Some(name.as_str()) {
                    return;
                }
                let s = &mut r.chip.sim;
                match got {
                    Ok(v) => {
                        s.runs = v.runs;
                        s.worker = Some(v.worker);
                        #[cfg(debug_assertions)]
                        if let Some(run) = (debug_sim().is_some_and(|(_, w)| w)
                            && r.chip.cur.is_none()
                            && s.fetching.is_none())
                        .then(|| s.runs.iter().find(|x| x.wave().is_some()).cloned())
                        .flatten()
                        {
                            r.sim_wave(run, cx);
                        }
                    }
                    Err(e) => s.note = Some(eda::error_text(&e).into()),
                }
                r.sim_follow(cx);
                // 主控台開著的那筆還在跑（或剛結束、還沒拿整份）：接下一段
                let s = &r.chip.sim;
                if let Some(c) = s.log.as_ref() {
                    if c.live || s.runs.iter().any(|x| x.id == c.id && x.active()) {
                        r.sim_log_more(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn sim_start(&mut self, flow: &'static str, cx: &mut Context<Self>) {
        let (Some(api), Some(name)) = (self.api.clone(), self.chip.sim.pick.clone()) else {
            return;
        };
        if self.chip.sim.starting {
            return;
        }
        self.last_step();
        self.chip.sim.starting = true;
        self.chip.sim.fetch_at = self.chip.cur.as_ref().map(|d| d.path().to_owned());
        self.chip.sim.follow_tab = Some(self.chip_tab_now());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (a, n) = (api.clone(), name.clone());
            let got = cx
                .background_executor()
                .spawn(async move { a.eda_start(&n, flow) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                r.chip.sim.starting = false;
                if r.chip.sim.pick.as_deref() != Some(name.as_str()) {
                    return cx.notify();
                }
                let s = &mut r.chip.sim;
                match got {
                    Ok(mut run) => {
                        s.worker = run.worker.take().or(s.worker.take());
                        s.follow = Some(run.id.clone());
                        let id = run.id.clone();
                        s.runs.insert(0, run);
                        // 像專業軟體送跑後下面的主控台跟著跑：直接打開這筆的 log
                        s.log = None;
                        r.sim_log(id, cx);
                    }
                    Err(e) => r.sim_note(eda::error_text(&e), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 這裡送的那筆結束了：還停在按的那個檔、那個分頁就打開波形（合成就展開看元件統計），沒跑成就展開 log；之後不再管它。
    /// 中間換到別的檔（或正在打開別的）：只更新左欄的紀錄，不蓋掉他正在看的
    fn sim_follow(&mut self, cx: &mut Context<Self>) {
        let s = &self.chip.sim;
        let Some(run) = (s.follow.as_ref())
            .and_then(|f| s.runs.iter().find(|r| r.id == *f))
            .filter(|r| !r.active())
            .cloned()
        else {
            return;
        };
        let free = s.fetch_at.as_deref() == self.chip.cur.as_ref().map(|d| d.path())
            && s.follow_tab == Some(self.chip_tab_now())
            && s.fetching.is_none()
            && self.chip.ex.fetching.is_none()
            && !self.chip.loading;
        self.chip.sim.follow = None;
        if run.wave().is_some() && free {
            self.sim_wave(run, cx);
        } else if run.scope() && free {
            self.sim_scope(run, cx);
        } else if run.netlist() && free {
            self.sim_sch(run.design.clone(), Some(run), cx);
        } else if (run.broken() || run.flow == "yosys") && self.chip.sim.log.is_none() {
            self.sim_log(run.id, cx);
        }
    }

    fn sim_cancel(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.eda_cancel(&id) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                if let Err(e) = got {
                    r.sim_note(eda::error_text(&e), cx);
                }
                r.sim_runs(cx);
            });
        })
        .detach();
    }

    /// 展開、收起一筆的主控台
    fn sim_log(&mut self, id: String, cx: &mut Context<Self>) {
        if self.chip.sim.log.as_ref().is_some_and(|c| c.id == id) {
            self.chip.sim.log = None;
            cx.notify();
            return;
        }
        self.chip.sim.gen += 1;
        self.chip.sim.log = Some(Console {
            id,
            gen: self.chip.sim.gen,
            log: LiveLog::default(),
            live: false,
            busy: false,
            err: None,
            scroll: ScrollHandle::new(),
            synth: None,
            compare: None,
        });
        self.sim_log_more(cx);
        cx.notify();
    }

    /// 主控台接下一段（第一次 since=0 拿整份）；原本捲在最底就跟著捲到底
    fn sim_log_more(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(c) = self.chip.sim.log.as_mut().filter(|c| !c.busy) else {
            return;
        };
        c.busy = true;
        let (id, gen, since) = (c.id.clone(), c.gen, c.log.since());
        cx.spawn(async move |this, cx| {
            let (a, i) = (api.clone(), id.clone());
            let got = cx
                .background_executor()
                .spawn(async move { a.eda_run_since(&i, since) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                let Some(c) = r.chip.sim.log.as_mut().filter(|c| c.gen == gen) else {
                    return;
                };
                c.busy = false;
                // offset 往下捲是負的；離最底 4 像素內算在最底（剛打開時兩個都是 0）
                let bottom = -c.scroll.offset().y >= c.scroll.max_offset().y - px(4.);
                match got {
                    Ok(run) => {
                        c.live = run.active();
                        c.err = None;
                        if run.synth.is_some() {
                            c.synth = run.synth.clone();
                        }
                        if run.compare.is_some() {
                            c.compare = run.compare.clone();
                        }
                        let before = c.log.text.len();
                        c.log.apply(&run);
                        if bottom && c.log.text.len() != before {
                            c.scroll.scroll_to_bottom();
                        }
                    }
                    Err(e) => {
                        c.live = false;
                        c.err = Some(format!("讀不到 log：{}", eda::error_text(&e)));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 打開設計的一個原始碼檔（後端給的文字存到快取再走 chip_open）；`line` 有給就亮那一行（從 1 起）
    pub(super) fn sim_src(
        &mut self,
        design: String,
        file: String,
        line: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let Some(api) = self.api.clone() else { return };
        // 已經開著這個檔：只換亮的那行
        let here = (self.chip.cur.as_ref()).and_then(|d| self.chip.sim.src_of.get(d.path()));
        if here.is_some_and(|(d, f)| *d == design && *f == file) {
            if let (Some(l), Some(super::Doc::Src(s))) = (line, self.chip.cur.as_mut()) {
                s.goto(l, &self.chip.src_scroll);
            }
            return cx.notify();
        }
        let Some(dir) = eda::dir() else {
            return self.sim_note("找不到快取資料夾，存不了原始碼".into(), cx);
        };
        if self.chip.sim.opening || self.chip.loading {
            return;
        }
        self.chip.sim.opening = true;
        self.chip.note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (a, d, f) = (api.clone(), design.clone(), file.clone());
            let got = cx
                .background_executor()
                .spawn(async move {
                    let g = a.eda_design(&d).map_err(|e| eda::error_text(&e))?;
                    eda::src_prune(&dir, &d, &g.files);
                    // 從範例開的檔沒有資料夾（Natasha 的連結會這樣給）：只有一個同名的就是它
                    let name = |x: &&eda::DesignFile| x.path.rsplit('/').next() == Some(f.as_str());
                    let mut same = g.files.iter().filter(name);
                    let hit = (g.files.iter().find(|x| x.path == f))
                        .or_else(|| same.next().filter(|_| same.next().is_none()))
                        .ok_or_else(|| format!("{d} 裡沒有 {f}"))?;
                    let p = eda::src_cache(&dir, &d, hit)?;
                    Ok::<_, String>((p, hit.path.clone(), g.rtl))
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                r.chip.sim.opening = false;
                if !r.same_api(&api) {
                    return cx.notify();
                }
                let got = got.map(|(p, file, rtl)| {
                    match rtl {
                        Some(x) => r.chip.sim.rtl.insert(design.clone(), x),
                        None => r.chip.sim.rtl.remove(&design),
                    };
                    (p, file)
                });
                match got {
                    Ok((p, file)) => {
                        r.chip
                            .titles
                            .insert(p.clone(), format!("{design} · {file}").into());
                        r.sim_of_ex(&p, &design);
                        r.chip.sim.src_of.insert(p.clone(), (design, file));
                        r.chip.goto = line.map(|l| (p.clone(), InChip::Line(l)));
                        r.chip_open(p, cx);
                    }
                    Err(e) => {
                        r.chip.note = Some(e.into());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// 波形選的那條訊號跳到原始碼（#719 ③）：宣告那行；drivers 是跳到寫它的那行（assign、always），
    /// 同一條再按換下一行。還沒讀過這個設計的解析結果就先讀（跟打開原始碼同一支）
    pub(super) fn sim_trace(&mut self, drivers: bool, cx: &mut Context<Self>) {
        let Some(super::Doc::Wave(o)) = self.chip.cur.as_ref() else {
            return;
        };
        let Some(path) = o.sel.and_then(|id| o.path_of(id)) else {
            self.chip.note = Some("先點一條訊號，再跳到原始碼".into());
            return cx.notify();
        };
        let Some(design) = self.sim_design_of_wave(&o.path).map(str::to_owned) else {
            self.chip.note = Some("這個波形不是從模擬開的，找不到原始碼".into());
            return cx.notify();
        };
        if self.chip.sim.rtl.contains_key(&design) {
            return self.sim_trace_go(design, path, drivers, cx);
        }
        let Some(api) = self.api.clone() else { return };
        if self.chip.sim.opening {
            return;
        }
        self.chip.sim.opening = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (a, d) = (api.clone(), design.clone());
            let got = cx
                .background_executor()
                .spawn(async move { a.eda_design(&d) })
                .await;
            let _ = this.update(cx, |r, cx| {
                r.chip.sim.opening = false;
                if !r.same_api(&api) {
                    return cx.notify();
                }
                match got.map(|g| g.rtl) {
                    Ok(Some(x)) => {
                        r.chip.sim.rtl.insert(design.clone(), x);
                        r.sim_trace_go(design, path, drivers, cx);
                    }
                    Ok(None) => {
                        r.chip.note = Some("後端還沒給訊號對原始碼的資料".into());
                        cx.notify();
                    }
                    Err(e) => {
                        r.chip.note = Some(format!("讀不到原始碼：{}", eda::error_text(&e)).into());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn sim_trace_go(
        &mut self,
        design: String,
        path: String,
        drivers: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(rtl) = self.chip.sim.rtl.get(&design) else {
            return;
        };
        let Some(sig) = rtl.locate(&path) else {
            self.chip.note = Some(
                match &rtl.error {
                    Some(e) => format!("原始碼解析失敗：{e}"),
                    None => format!("原始碼裡找不到 {path}"),
                }
                .into(),
            );
            return cx.notify();
        };
        let at = |f: &str, l: usize| format!("{f}:{l}");
        let list = (sig.drivers.iter())
            .map(|d| at(&d.file, d.line))
            .collect::<Vec<_>>()
            .join("、");
        let (file, line, note) = if drivers {
            if sig.drivers.is_empty() {
                self.chip.note = Some(
                    format!(
                        "{}：原始碼裡沒有寫它的地方（{}，可能是輸入）",
                        sig.name, sig.kind
                    )
                    .into(),
                );
                return cx.notify();
            }
            let k = match &self.chip.sim.trace {
                Some((p, k)) if *p == path => (k + 1) % sig.drivers.len(),
                _ => 0,
            };
            self.chip.sim.trace = Some((path, k));
            let d = &sig.drivers[k];
            let n = sig.drivers.len();
            (
                d.file.clone(),
                d.line,
                format!(
                    "{}：寫它的第 {}／{n} 處（{list}）；回波形再按 D 換下一處",
                    sig.name,
                    k + 1
                ),
            )
        } else {
            let w = if sig.width > 1 {
                format!(" [{}:0]", sig.width - 1)
            } else {
                String::new()
            };
            let by = if list.is_empty() {
                String::new()
            } else {
                format!("；寫它的在 {list}（波形按 D 跳過去）")
            };
            (
                sig.file.clone(),
                sig.line,
                format!(
                    "{}{w}：{} 宣告在 {}{by}",
                    sig.name,
                    sig.kind,
                    at(&sig.file, sig.line)
                ),
            )
        };
        self.sim_src(design, file, Some(line), cx);
        self.chip.note = Some(note.into());
        cx.notify();
    }

    /// 開著的檔是哪個設計（範例）的哪個檔；不屬於任何設計、範例的，設計名寫「本機檔」。
    /// 沒開檔就照左欄選的範例、設計（檔名填它先開的那個），都沒選是 None
    pub(crate) fn chip_where(&self) -> Option<(String, String)> {
        // 我的晶片：名字、程式、波形、電路都不帶，只說在哪一站（mine_seen）
        if self.mychip_on() {
            return None;
        }
        let Some(p) = self.chip.cur.as_ref().map(|d| d.path()) else {
            if self.chip.jr.open {
                let none = nook_core::natasha::NO_FILE;
                return Some((nook_core::journey::EXAMPLE.into(), none.into()));
            }
            if let Some(x) = self.ex_picked() {
                return Some((x.seen_name().into_owned(), x.first_name().to_owned()));
            }
            let d = self.chip.sim.pick.clone()?;
            let f = (self.sim_first_src(&d))
                .or_else(|| self.sim_files(&d).first().map(|f| f.path.clone()))
                .unwrap_or_else(|| nook_core::natasha::NO_FILE.into());
            return Some((d, f));
        };
        Some(match self.chip.sim.src_of.get(p) {
            Some((_, f)) => (self.chip_design(p)?, f.clone()),
            None => (
                (self.chip_design(p)).unwrap_or_else(|| nook_core::natasha::LOCAL_DESIGN.into()),
                super::file_name(p),
            ),
        })
    }

    /// 這個檔是後端哪個設計、範例的；None 是使用者自己電腦上的檔（不知道從哪來的也算）
    fn chip_design(&self, p: &Path) -> Option<String> {
        (self.chip.sim.src_of.get(p).map(|(d, _)| d.clone()))
            .or_else(|| self.sim_design_of_wave(p).map(str::to_owned))
            .or_else(|| self.ex_here(p).map(|x| x.seen_name().into_owned()))
    }

    /// 晶片頁開著使用者自己電腦上的檔：Natasha 欄這時不連後端（#921）
    pub(crate) fn chip_local(&self) -> Option<&Path> {
        let p = self.chip.cur.as_ref()?.path();
        (self.chip_design(p).is_none() && !self.mychip_on()).then_some(p)
    }

    /// 看著「自己寫」時框裡的字（上面蓋著動手題、改數值、說明就不是在寫）
    pub(crate) fn chip_mine(&self) -> Option<&str> {
        let over = self.chip.about || self.drilling().is_some() || self.sweeping().is_some();
        (self.writing().filter(|_| !over && !self.chip.jr.open)).map(|w| w.code())
    }

    /// 給 Natasha：開著哪個設計的哪個檔、檔裡的內容（#838）。原始碼帶選的那行（那行的字當 selection），
    /// 波形帶游標時間，版圖帶勾著的圖層；本機開的檔不屬於任何設計、範例，設計名寫「本機檔」。
    /// 左欄的模擬狀態、log、合成統計寫在內容前面（#919）；只選了範例沒開檔就寫明沒開
    pub(crate) fn chip_at(&self) -> Option<nook_core::natasha::ChipAt> {
        use nook_core::chip_text::{unopened, with_note};
        let (design, file) = self.chip_where()?;
        // 自己寫：他問的這一次帶上框裡的字；範例的檔、模擬的 log 都不帶，題目和結果在 visible
        if let Some(w) = self.chip_mine() {
            return Some(nook_core::natasha::ChipAt::writing(design, file, w));
        }
        let sim = self.sim_tell(&design);
        let mut at = nook_core::natasha::ChipAt {
            design,
            file,
            ..Default::default()
        };
        let Some(doc) = self.chip.cur.as_ref() else {
            if self.chip.jr.open {
                at.lesson = self.chip.jr.study.key(); // 看到哪一站寫在 visible
                return Some(at);
            }
            let x = self.ex_picked();
            let files: Vec<String> = match x {
                Some(x) => x.files.iter().map(|f| f.name.clone()).collect(),
                None => (self.sim_files(&at.design).iter())
                    .map(|f| f.path.clone())
                    .collect(),
            };
            at.text = with_note(x, true, sim, |_| Some(unopened(files.into_iter())));
            return Some(at);
        };
        match doc {
            super::Doc::Src(s) => {
                at.line = s.picked().map(|r| *r.start() as u32 + 1);
                at.selection = (s.picked_text())
                    .map(|l| l.trim().to_owned())
                    .filter(|l| !l.is_empty());
            }
            super::Doc::Wave(o) => {
                at.wave_at = o.cursor.map(|c| nook_core::wave::fmt_time(o.scale, c));
            }
            super::Doc::Gds(g) => at.layers = g.shown_layers(),
            super::Doc::Sch(_) | super::Doc::Scope(_) => {}
        }
        // 主控台、「我的設計」點開的原始碼不是從範例開的：左欄點開的就是這個設計的範例，一樣帶它的說明
        let x = self.ex_here(doc.path()).or_else(|| {
            (self.ex_picked().filter(|x| x.seen_name() == at.design))
                .map(std::borrow::Cow::Borrowed)
        });
        at.text = with_note(x.as_deref(), true, sim, |max| match doc {
            _ if self.sweeping().is_some() => self.sweeping().map(|s| s.tell(max)),
            super::Doc::Src(s) => Some(s.tell(&self.chip.src_scroll, max)),
            super::Doc::Wave(o) => o.tell((&at.design, &at.file), max),
            super::Doc::Gds(g) => Some(g.tell(max)),
            super::Doc::Sch(s) => Some(s.tell(max)),
            super::Doc::Scope(s) => Some(s.tell(max)),
        });
        Some(at)
    }

    /// 開著檔時左欄（範例和模擬的清單）還看得到
    fn chip_side(&self) -> bool {
        self.main_w >= super::SIDE_MIN_W && !crate::split::folded(crate::split::CHIP_LIST.key)
    }

    /// 這個設計的模擬在左欄看得到：右邊「說明」裡同一筆就不再攤一份 log
    pub(super) fn sim_beside(&self, design: &str) -> bool {
        self.chip_side() && self.ex_shows_sim(design)
    }

    /// 給 Natasha 的模擬那塊：狀態、列出來的幾筆、展開的 log 和合成統計、畫面上寫的錯。
    /// 左欄看得到才帶（窄視窗開了檔就收起來）；正在看的就是這個設計（`design`）時收起來也帶
    fn sim_tell(&self, design: &str) -> Option<String> {
        use nook_core::chip_text::{sim, Console, Sim};
        let c = &self.chip;
        let s = &c.sim;
        let side = c.cur.is_none() || self.chip_side();
        let pick = s.pick.as_deref().filter(|p| {
            *p == design || side && (self.ex_shows_sim(p) || !self.ex_designs().contains(p))
        });
        let shown = if s.more { usize::MAX } else { RECENT };
        // `chip.note` 不帶：開自己電腦上的檔失敗時，那行寫著本機的檔名，畫面卻還停在家裡的設計（#921）
        let notes = [
            s.note.as_deref().filter(|_| side),
            self.ex_note().filter(|_| side),
        ];
        sim(&Sim {
            design: pick.unwrap_or_default(),
            worker: s.worker.as_ref(),
            starting: pick.is_some() && s.starting,
            notes: notes.into_iter().flatten().collect(),
            runs: pick.map_or(&[], |_| &s.runs[..s.runs.len().min(shown)]),
            log: s.log.as_ref().map(|l| Console {
                id: &l.id,
                log: &l.log,
                err: l.err.as_deref(),
                synth: l.synth.as_ref(),
                compare: l.compare.as_ref(),
            }),
        })
    }

    /// 這個檔是後端的設計 `design` 跑出來的（後段流程的版圖），`what` 是哪一份
    pub(super) fn sim_from(&mut self, p: PathBuf, design: &str, what: String) {
        self.chip.sim.src_of.insert(p, (design.to_owned(), what));
    }

    /// `p` 是從範例點過來的（選著的範例就是這個設計）：分頁列、說明照那個範例，點得回去
    fn sim_of_ex(&mut self, p: &Path, design: &str) {
        let ex = (self.ex_picked())
            .filter(|x| x.design.as_deref() == Some(design))
            .map(|x| x.id.clone());
        if let Some(id) = ex {
            self.ex_shown(p, &id);
        }
    }

    /// 這張合成的電路圖是哪個設計的
    pub(super) fn sim_netlist_of(&self, p: &Path) -> Option<&str> {
        let (design, what) = self.chip.sim.src_of.get(p)?;
        (what == eda::NETLIST).then_some(design)
    }

    /// 這個原始碼檔所屬設計開過的波形（沒有就不能點訊號名）
    pub(super) fn sim_wave_of(&self, src: &Path) -> Option<PathBuf> {
        let (design, _) = self.chip.sim.src_of.get(src)?;
        self.chip.sim.waves.get(design).cloned()
    }

    /// 這個原始碼的設計最近一筆有波形、還沒下載的 run：分頁列照樣有「波形」，點了才下載
    pub(super) fn sim_wave_run_of(&self, src: &Path) -> Option<&Run> {
        let (design, _) = self.chip.sim.src_of.get(src)?;
        (self.chip.sim.runs.iter()).find(|r| r.design == *design && r.wave().is_some())
    }

    /// 模擬紀錄裡看得到這個設計合成好的電路圖
    pub(super) fn sim_synthed(&self, design: &str) -> bool {
        (self.chip.sim.runs.iter()).any(|r| r.design == design && r.netlist())
    }

    /// 分頁列點「波形」：照 id 找回那筆下載打開（正在下載、正在開別的就不重送）
    pub(super) fn sim_wave_by_id(&mut self, id: &str, cx: &mut Context<Self>) {
        let s = &self.chip.sim;
        if s.busy() || self.chip.loading {
            return;
        }
        if let Some(run) = s.runs.iter().find(|r| r.id == id).cloned() {
            self.sim_wave(run, cx);
        }
    }

    /// 這個波形檔是哪個設計跑出來的（從模擬紀錄開的才有）
    pub(super) fn sim_design_of_wave(&self, wave: &Path) -> Option<&str> {
        (self.chip.sim.waves.iter())
            .find(|(_, p)| p.as_path() == wave)
            .map(|(d, _)| d.as_str())
    }

    /// 這個波形檔的設計存過的視圖（從模擬開的才有）
    pub(super) fn sim_view_for(&self, wave: &Path) -> Option<&WaveSave> {
        self.chip.sim.views.get(self.sim_design_of_wave(wave)?)
    }

    /// 波形現在的樣子（勾的訊號、進位、時間、游標、書籤）存成這個設計的視圖，下次從模擬打開就照這樣
    pub(super) fn sim_save_view(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(super::Doc::Wave(o)) = self.chip.cur.as_ref() else {
            return;
        };
        let Some(design) = self.sim_design_of_wave(&o.path).map(str::to_owned) else {
            return;
        };
        if self.chip.sim.saving {
            return;
        }
        let picked: Vec<_> = o.picked.iter().map(|&id| (id, o.rx(id))).collect();
        let t = ViewTime {
            win: o.win,
            cursor: o.cursor,
            cursor2: o.cursor2,
            marks: o.marks.clone(),
        };
        let view = WaveSave::new(&o.tree, o.scale, &picked, t);
        self.chip.sim.saving = true;
        // 送出之後又動的還是沒存
        self.chip.own = false;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (a, v, d) = (api.clone(), view.clone(), design.clone());
            let got = cx
                .background_executor()
                .spawn(async move { a.eda_view_put(&d, &v) })
                .await;
            let _ = this.update(cx, |r, cx| {
                r.chip.sim.saving = false;
                r.chip.own |= got.is_err();
                if !r.same_api(&api) {
                    return cx.notify();
                }
                r.chip.note = Some(match got {
                    Ok(()) => {
                        r.chip.sim.views.insert(design.clone(), view);
                        format!("存好了：下次打開 {design} 的波形會照現在這樣").into()
                    }
                    Err(ApiError::Http(413)) => "訊號或書籤太多，存不了".into(),
                    Err(e) => format!("存不了視圖：{}", eda::error_text(&e)).into(),
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// 設計裡第一個原始碼檔（分頁「原始碼」先開它）
    pub(super) fn sim_first_src(&self, design: &str) -> Option<String> {
        (self.sim_files(design).iter())
            .map(|f| f.path.clone())
            .find(|p| {
                eda::SRC_EXTS.iter().any(|e| {
                    p.rsplit_once('.')
                        .is_some_and(|(_, x)| x.eq_ignore_ascii_case(e))
                })
            })
    }

    /// 清單裡的這個設計
    pub(super) fn sim_design(&self, design: &str) -> Option<&Design> {
        (self.chip.sim.designs.iter().flatten()).find(|g| g.name == design)
    }

    /// 設計的檔（清單那支不帶文字，只有路徑）
    fn sim_files(&self, design: &str) -> &[DesignFile] {
        self.sim_design(design).map_or(&[], |g| g.files.as_slice())
    }

    /// 原始碼頁左邊：同一個設計的檔，現在這個標出來（本機開的檔沒有）
    pub(super) fn sim_src_files(
        &self,
        path: &Path,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (design, now) = self.chip.sim.src_of.get(path)?;
        let files = self.sim_files(design);
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .pb(px(4.))
                        .text_size(tx(12.))
                        .text_color(rgb(t.muted))
                        .child(format!("{design} 的原始碼")),
                )
                .children(files.iter().enumerate().map(|(i, f)| {
                    let on = f.path == *now;
                    let (d, p) = (design.clone(), f.path.clone());
                    div()
                        .id(("chip-src-file", i))
                        .px(px(6.))
                        .py(px(3.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .truncate()
                        .text_size(tx(13.))
                        .map(|x| {
                            if on {
                                x.bg(rgb(t.sel)).font_weight(FontWeight::MEDIUM)
                            } else {
                                x.hover(|x| x.bg(rgb(t.hover)))
                            }
                        })
                        .child(f.path.clone())
                        .on_click(
                            cx.listener(move |r, _, _, cx| {
                                r.sim_src(d.clone(), p.clone(), None, cx)
                            }),
                        )
                }))
                .into_any_element(),
        )
    }

    /// 下載波形到快取，好了用晶片頁開本機檔那條路打開
    fn sim_wave(&mut self, run: Run, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(name) = run.wave() else { return };
        let Some(dir) = eda::dir() else {
            return self.sim_note("找不到快取資料夾，存不了波形".into(), cx);
        };
        self.chip.sim.fetching = Some(run.id.clone());
        self.chip.sim.synthing = false;
        self.chip.sim.fetch_at = self.chip.cur.as_ref().map(|d| d.path().to_owned());
        self.chip.sim.note = None;
        let n = self.wait("sim-open", cx);
        let title = SharedString::from(run.title());
        let design = run.design.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let d = design.clone();
            let (got, view) = cx
                .background_executor()
                .spawn(async move {
                    // 視圖讀不到（還沒上線、網路）就照預設開，不擋波形
                    let view = a.eda_view(&d).ok().flatten();
                    (a.eda_artifact(&run, name, &dir), view)
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                // 再試一次之後，晚回來的那次丟掉
                if !r.newest("sim-open", n) {
                    return;
                }
                r.chip.sim.fetching = None;
                if !r.same_api(&api) {
                    return cx.notify();
                }
                match view {
                    Some(v) => r.chip.sim.views.insert(design.clone(), v),
                    None => r.chip.sim.views.remove(&design),
                };
                match got {
                    Ok(p) => {
                        r.chip.titles.insert(p.clone(), title);
                        r.chip.sim.waves.insert(design, p.clone());
                        r.chip_open(p, cx);
                    }
                    Err(e) => r.sim_note(e, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 讀示波器的曲線存到快取，好了用同一條路打開
    fn sim_scope(&mut self, run: Run, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(dir) = eda::dir() else {
            return self.sim_note("找不到快取資料夾，存不了曲線".into(), cx);
        };
        self.chip.sim.fetching = Some(run.id.clone());
        self.chip.sim.synthing = false;
        self.chip.sim.fetch_at = self.chip.cur.as_ref().map(|d| d.path().to_owned());
        self.chip.sim.note = None;
        let n = self.wait("sim-open", cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (a, id) = (api.clone(), run.id.clone());
            let got = cx
                .background_executor()
                .spawn(async move { a.eda_scope(&id, &dir) })
                .await;
            let _ = this.update(cx, |r, cx| {
                // 再試一次之後，晚回來的那次丟掉
                if !r.newest("sim-open", n) {
                    return;
                }
                r.chip.sim.fetching = None;
                if !r.same_api(&api) {
                    return cx.notify();
                }
                match got {
                    Ok(p) => {
                        r.chip.titles.insert(p.clone(), run.title().into());
                        // 記是哪個設計的：不然會被當成使用者自己電腦上的檔
                        (r.chip.sim.src_of).insert(p.clone(), (run.design, "示波器".into()));
                        r.chip_open(p, cx);
                    }
                    Err(e) => r.sim_note(e, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 他按了另一步（換分頁、電路圖、跑模擬）：前一步還在路上的、沒弄成的都收掉，只算最後按的
    pub(super) fn last_step(&mut self) {
        self.give_up("ex-open");
        self.give_up("sim-open");
        self.chip.ex.fetching = None;
        self.chip.ex.bad = None;
        let s = &mut self.chip.sim;
        s.fetching = None;
        s.fetch_at = None;
        s.note = None;
    }

    /// 開著檔的時候左欄看不到：分頁列右邊寫模擬機正在做什麼、哪裡沒成（true）
    pub(super) fn sim_doing(&self) -> Option<(SharedString, bool)> {
        let s = &self.chip.sim;
        let cur = self.chip.cur.as_ref().map(|d| d.path());
        // 換到別的檔就不寫了：那是上一個檔的事
        if let Some(e) = s.note.as_ref().filter(|_| s.note_at.as_deref() == cur) {
            return Some((e.clone(), true));
        }
        if s.fetch_at.as_deref() != cur {
            return None;
        }
        let doing = if s.fetching.is_none() {
            if !s.starting && s.follow.is_none() {
                return None;
            }
            if s.follow_tab == Some(self.chip_tab_now()) {
                "在跑，好了會自己打開…"
            } else {
                "在跑，好了在左邊的紀錄打開"
            }
        } else if s.synthing {
            "準備電路圖，沒合成過的要等幾秒…"
        } else {
            "下載中…"
        };
        Some((doing.into(), false))
    }

    /// 打開合成的電路圖。`run` 有給就是那一筆；沒給就拿這個設計最近合成好的，
    /// 還沒有就送 Yosys、等它跑完（最多 3 分鐘）
    pub(super) fn sim_sch(&mut self, design: String, run: Option<Run>, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(dir) = eda::dir() else {
            return self.sim_note("找不到快取資料夾，存不了電路圖".into(), cx);
        };
        // 沒指定哪一筆的可能要送合成：同一個設計連按不重送。換了設計就準備新的，
        // 上一個照樣在後端合成，好了不跳出來
        if self.chip.loading || run.is_none() && self.chip.sim.fetching.as_ref() == Some(&design) {
            return;
        }
        if self.chip.sim.pick.as_deref() != Some(design.as_str()) {
            self.sim_pick(design.clone(), cx);
        }
        // 有給哪一筆的也可能是跑完自己開的，不是他按的
        if run.is_none() {
            self.last_step();
        }
        let s = &mut self.chip.sim;
        s.fetching = Some(run.as_ref().map_or(&design, |r| &r.id).clone());
        s.synthing = run.is_none();
        s.note = None;
        let from = self.chip.cur.as_ref().map(|d| d.path().to_owned());
        s.fetch_at = from.clone();
        let n = self.wait("sim-open", cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (a, d, x) = (api.clone(), design.clone(), run.clone());
            let got = cx
                .background_executor()
                .spawn(async move {
                    if let Some(x) = x {
                        return a.eda_netlist_of(&x, &dir).map(Some);
                    }
                    let end = std::time::Instant::now() + Duration::from_secs(180);
                    a.eda_netlist(&d, &dir, || {
                        std::thread::sleep(Duration::from_secs(1));
                        std::time::Instant::now() < end
                    })
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                // 再試一次之後，晚回來的那次丟掉
                if !r.newest("sim-open", n) {
                    return;
                }
                r.chip.sim.fetching = None;
                if !r.same_api(&api) {
                    return cx.notify();
                }
                // 等的時候去看別的檔了：不把人拉走
                let here = r.chip.cur.as_ref().map(|d| d.path()) == from.as_deref();
                let mut note = None;
                match got {
                    Ok(Some(p)) if here => {
                        let title = match &run {
                            Some(x) => x.title(),
                            // 範例的電路圖：標題跟它別頁一樣
                            None => (r.ex_picked())
                                .filter(|x| x.design.as_deref() == Some(design.as_str()))
                                .map_or_else(|| format!("{design} · 電路圖"), |x| x.title.clone()),
                        };
                        r.chip.titles.insert(p.clone(), title.into());
                        r.sim_of_ex(&p, &design);
                        r.sim_from(p.clone(), &design, eda::NETLIST.into());
                        r.chip_open(p, cx);
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => {
                        note = Some("還在合成，等一下再按一次「電路圖」".into());
                    }
                    Err(e) => note = Some(e),
                }
                if let Some(e) = note {
                    // 寫在按的那個檔，不是現在開著的。一律說是哪個設計：左欄哪個檔都看得到，
                    // 按的時候也可能開著自己的檔
                    let ex = r
                        .chip
                        .ex
                        .known()
                        .find(|x| x.design.as_ref() == Some(&design));
                    let of = ex.map_or(&design, |x| &x.title);
                    r.sim_note(format!("「{of}」{e}"), cx);
                    r.chip.sim.note_at = from;
                }
                // 剛送的那筆也列進紀錄
                if run.is_none() && r.chip.sim.pick.as_ref() == Some(&design) {
                    r.sim_runs(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 這個檔是模擬機的設計跑出來的
    pub(super) fn sim_has(&self, path: &Path) -> bool {
        self.chip.sim.src_of.contains_key(path)
    }

    /// 電路圖點了元件：開同一個設計的 `file`，亮第 `line` 行
    pub(super) fn sim_src_from(&mut self, file: String, line: usize, cx: &mut Context<Self>) {
        let here = (self.chip.cur.as_ref()).and_then(|d| self.chip.sim.src_of.get(d.path()));
        if let Some((design, _)) = here.cloned() {
            self.sim_src(design, file, Some(line), cx);
        }
    }

    /// 範例標題的「重新整理」：範例、設計和選的設計的紀錄一起重讀
    pub(super) fn chip_reload(&mut self, cx: &mut Context<Self>) {
        self.sim_load(cx);
        self.sim_runs(cx);
        self.ex_load(cx);
    }

    /// 左欄「我的設計」：模擬機回報、又不屬任何範例的設計（範例的設計在範例底下跑，見 ex_item）。
    /// 沒有就整塊不畫
    pub(super) fn sim_view(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = &self.chip.sim;
        self.api.as_ref()?;
        let small = |x: String| div().text_size(tx(12.)).text_color(rgb(t.muted)).child(x);
        let ex = self.ex_designs();
        let mine: Vec<(usize, &Design)> = (s.designs.as_deref().unwrap_or_default().iter())
            .enumerate()
            .filter(|(_, g)| !ex.contains(&g.name.as_str()))
            .collect();
        // 選的設計不在清單上（清單還沒讀到、或剛送的），也不是範例的：照樣放在最後
        let stray = (s.pick.as_deref())
            .filter(|p| !ex.contains(p) && !mine.iter().any(|(_, g)| g.name == *p));
        if mine.is_empty() && stray.is_none() {
            return None;
        }
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .pb(px(12.))
            .mb(px(8.))
            .border_b_1()
            .border_color(rgb(t.line))
            .child(div().font_weight(FontWeight::MEDIUM).child("我的設計"));
        // 選的設計：鈕和紀錄接在它底下，跟它圍在同一塊
        col = col.children(mine.into_iter().map(|(i, g)| {
            let on = s.pick.as_deref() == Some(g.name.as_str());
            let name = g.name.clone();
            let row = div()
                .id(("sim-design", i))
                .px(px(8.))
                .py(px(4.))
                .rounded(px(6.))
                .cursor_pointer()
                .when(!on, |d| d.hover(|d| d.bg(rgb(t.hover))))
                .child(
                    div()
                        .truncate()
                        .text_size(tx(13.))
                        .when(on, |d| d.font_weight(FontWeight::MEDIUM))
                        .child(g.name.clone()),
                )
                .child(small(g.info()))
                .on_click(cx.listener(move |r, _, _, cx| {
                    if r.chip.sim.pick.as_deref() != Some(name.as_str()) {
                        r.sim_pick(name.clone(), cx);
                    }
                }));
            if !on {
                return row.into_any_element();
            }
            div()
                .rounded(px(8.))
                .pb(px(8.))
                .bg(rgb(t.sel))
                .child(row)
                .child(self.sim_picked(true, t, cx))
                .into_any_element()
        }));
        if stray.is_some() {
            col = col.child(self.sim_picked(true, t, cx));
        }
        Some(col.into_any_element())
    }

    /// 選的設計底下：送 Icarus／Verilator 的鈕、最近幾筆；`src` 時多一排原始碼鈕
    /// （範例底下不放：RTL 那一步就是它）
    pub(super) fn sim_picked(&self, src: bool, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.chip.sim;
        let none = Design::default(); // 清單還沒讀到這個設計：先給不挑檔的那幾種
        let flows: Vec<_> = (s.designs.iter().flatten())
            .find(|d| Some(&d.name) == s.pick.as_ref())
            .unwrap_or(&none)
            .flows()
            .collect();
        div()
            .px(px(8.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .pt(px(4.))
                    .children(flows.into_iter().map(|(flow, label)| {
                        Button::new(SharedString::from(format!("sim-{flow}")))
                            .small()
                            .icon(Lucide::Play)
                            .label(label)
                            .tooltip(flow_tip(flow))
                            .disabled(s.starting)
                            .on_click(cx.listener(move |r, _, _, cx| r.sim_start(flow, cx)))
                    })),
            )
            .children(src.then(|| self.sim_src_links(t, cx)).flatten())
            .children(
                (s.runs.iter())
                    .take(if s.more { usize::MAX } else { RECENT })
                    .map(|run| self.sim_run(run, true, t, cx)),
            )
            .children((s.runs.len() > RECENT).then(|| {
                Button::new("sim-more")
                    .ghost()
                    .xsmall()
                    .label(if s.more {
                        "收起".to_string()
                    } else {
                        format!("更早的 {} 筆", s.runs.len() - RECENT)
                    })
                    .on_click(cx.listener(|r, _, _, cx| {
                        r.chip.sim.more = !r.chip.sim.more;
                        cx.notify();
                    }))
            }))
            .into_any_element()
    }

    /// 選的設計的原始碼檔：一個一個小鈕，點了打開
    fn sim_src_links(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let design = self.chip.sim.pick.clone()?;
        let files = self.sim_files(&design);
        if files.is_empty() {
            return None;
        }
        let base = |p: &str| p.rsplit(['/', '\\']).next().unwrap_or(p).to_owned();
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(2.))
                .pt(px(2.))
                .child(
                    div()
                        .text_size(tx(12.))
                        .text_color(rgb(t.muted))
                        .mr(px(2.))
                        .child("原始碼"),
                )
                .children(files.iter().take(SRC_SHOWN).enumerate().map(|(i, f)| {
                    let (d, p) = (design.clone(), f.path.clone());
                    Button::new(("sim-src", i))
                        .ghost()
                        .xsmall()
                        .label(base(&f.path))
                        .tooltip(f.path.clone())
                        .disabled(self.chip.sim.opening)
                        .on_click(
                            cx.listener(move |r, _, _, cx| {
                                r.sim_src(d.clone(), p.clone(), None, cx)
                            }),
                        )
                }))
                .children((files.len() > SRC_SHOWN).then(|| {
                    div()
                        .text_size(tx(12.))
                        .text_color(rgb(t.muted))
                        .child(format!(
                            "還有 {} 個，打開一個後在左邊看全部",
                            files.len() - SRC_SHOWN
                        ))
                }))
                .into_any_element(),
        )
    }

    /// 主控台：一行一列，錯誤字樣標警告色；指到原始碼的那行加底線，點了跳過去
    fn sim_console(
        &self,
        c: &Console,
        design: &str,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let files = self.sim_files(design);
        let text = &c.log.text;
        let all: Vec<&str> = text.lines().collect();
        let skip = all.len().saturating_sub(CONSOLE_LINES);
        let body: Vec<AnyElement> = if c.log.len.is_none() && c.err.is_none() {
            vec![div().child("讀取中…").into_any_element()]
        } else if text.trim().is_empty() && c.err.is_none() {
            vec![div()
                .child(if c.live {
                    "還沒有輸出…"
                } else {
                    "沒有 log"
                })
                .into_any_element()]
        } else {
            all[skip..]
                .iter()
                .enumerate()
                .map(|(i, l)| {
                    let bad = eda::log_bad(l);
                    let warn = !bad && l.to_ascii_lowercase().contains("warning");
                    let line = div()
                        .id(SharedString::from(format!("sim-log-{}-{i}", c.id)))
                        .whitespace_normal()
                        .when(bad, |d| d.text_color(rgb(t.warn)))
                        .when(warn, |d| d.text_color(rgb(t.accent)))
                        .child(l.to_string());
                    match eda::log_ref(l, files) {
                        Some((fi, n)) => {
                            let (d, p) = (design.to_owned(), files[fi].path.clone());
                            line.underline()
                                .cursor_pointer()
                                .hover(|x| x.bg(rgb(t.hover)))
                                .on_click(cx.listener(move |r, _, _, cx| {
                                    r.sim_src(d.clone(), p.clone(), Some(n), cx)
                                }))
                                .into_any_element()
                        }
                        None => line.into_any_element(),
                    }
                })
                .collect()
        };
        let high = self.pane_auto(&SIM_LOG, SIM_LOG.def);
        // 行數少的時候比 high 矮：拖從現在畫的高算
        let now = unpx(c.scroll.bounds().size.height);
        let text = div()
            .id(SharedString::from(format!("sim-log-text-{}", c.id)))
            .track_scroll(&c.scroll)
            .max_h(px(high))
            .overflow_y_scroll()
            .p(px(6.))
            .rounded(px(6.))
            .bg(rgb(t.panel))
            .text_size(tx(11.))
            .font_family(cx.theme().mono_font_family.clone())
            .when(skip > 0, |d| {
                d.child(
                    div()
                        .text_color(rgb(t.muted))
                        .child(format!("（前面 {skip} 行略過）")),
                )
            })
            .children(body)
            .children(
                c.err
                    .clone()
                    .map(|e| div().text_color(rgb(t.warn)).child(e)),
            );
        div()
            .child(text)
            .child(self.splitter_at(&SIM_LOG, now, t, cx))
            .into_any_element()
    }

    /// 一筆 run：狀態和鈕同一列（取消、打開波形、看 log），放不下才換行
    /// `full` 才在底下攤開 log 和合成、比對的結果
    pub(super) fn sim_run(
        &self,
        run: &Run,
        full: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let s = &self.chip.sim;
        let id = run.id.clone();
        let tag = |what: &str| SharedString::from(format!("sim-{what}-{id}"));
        let color = match run.status.as_str() {
            "failed" | "timeout" => t.warn,
            "done" => t.fg,
            _ => t.muted,
        };
        let mut b = div().flex().flex_col().gap(px(2.)).pt(px(4.));
        let mut btns = div().flex().items_center().gap(px(4.)).child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(tx(12.))
                .text_color(rgb(color))
                .child(run.line()),
        );
        if run.active() {
            let i = id.clone();
            btns = btns.child(
                Button::new(tag("cancel"))
                    .ghost()
                    .xsmall()
                    .label("取消")
                    .on_click(cx.listener(move |r, _, _, cx| r.sim_cancel(i.clone(), cx))),
            );
        }
        let late = self.waits.late("sim-open");
        if run.wave().is_some() {
            let busy = s.busy();
            let mine = s.fetching.as_deref() == Some(id.as_str());
            let r0 = run.clone();
            btns = btns.child(
                Button::new(tag("wave"))
                    .ghost()
                    .xsmall()
                    .label(match (mine, late) {
                        (true, true) => AGAIN,
                        (true, false) => "下載中…",
                        _ => "打開波形",
                    })
                    .disabled(busy && !(mine && late) || self.chip.loading)
                    .on_click(cx.listener(move |r, _, _, cx| r.sim_wave(r0.clone(), cx))),
            );
        }
        if run.scope() {
            let mine = s.fetching.as_deref() == Some(id.as_str());
            let r0 = run.clone();
            btns = btns.child(
                Button::new(tag("scope"))
                    .ghost()
                    .xsmall()
                    .label(match (mine, late) {
                        (true, true) => AGAIN,
                        (true, false) => "下載中…",
                        _ => "打開示波器",
                    })
                    .disabled(s.busy() && !(mine && late) || self.chip.loading)
                    .on_click(cx.listener(move |r, _, _, cx| r.sim_scope(r0.clone(), cx))),
            );
        }
        if run.netlist() {
            let mine = s.fetching.as_deref() == Some(id.as_str());
            let r0 = run.clone();
            btns = btns.child(
                Button::new(tag("sch"))
                    .ghost()
                    .xsmall()
                    .label(match (mine, late) {
                        (true, true) => AGAIN,
                        (true, false) => "下載中…",
                        _ => "打開電路圖",
                    })
                    .disabled(s.busy() && !(mine && late) || self.chip.loading)
                    .on_click(cx.listener(move |r, _, _, cx| {
                        r.sim_sch(r0.design.clone(), Some(r0.clone()), cx)
                    })),
            );
        }
        let open = s.log.as_ref().filter(|c| c.id == id);
        {
            let i = id.clone();
            btns = btns.child(
                Button::new(tag("log"))
                    .ghost()
                    .xsmall()
                    .label(if open.is_some() {
                        "收起 log"
                    } else {
                        "看 log"
                    })
                    .on_click(cx.listener(move |r, _, _, cx| r.sim_log(i.clone(), cx))),
            );
        }
        b = b.child(btns);
        // 只寫「排隊中」像是沒反應：說要等多久，或模擬機為什麼還沒接
        if run.status == "queued" {
            let why = (s.worker.as_ref())
                .filter(|w| w.busy || !w.online)
                .map_or("通常十幾秒內就開始，不用再按".into(), |w| {
                    w.text()
                });
            b = b.child(div().text_size(tx(12.)).text_color(rgb(t.muted)).child(why));
        }
        if let Some(c) = open.filter(|_| full) {
            b = b.children(c.compare.as_ref().map(|v| sim_compare(&run.id, v, t)));
            b = b.children(c.synth.as_ref().map(|y| sim_synth(y, t)));
            b = b.child(self.sim_console(c, &run.design, t, cx));
        }
        b.into_any_element()
    }
}

/// 開發版：`NOOK_OPEN=chip:sim:<設計>[:wave]` 一打開就選這個設計，加 `:wave` 再打開它最新的波形（截圖檢查用）
#[cfg(debug_assertions)]
fn debug_sim() -> Option<(String, bool)> {
    let s = std::env::var("NOOK_OPEN").ok()?;
    let rest = s.strip_prefix("chip:sim:")?;
    Some(match rest.strip_suffix(":wave") {
        Some(n) => (n.to_owned(), true),
        None => (rest.to_owned(), false),
    })
}

/// Yosys 合成的結果：一句總數，底下每種元件一列（多的在前）：`×4  正反器，非同步重置  $adff`
fn sim_synth(y: &Synth, t: &Tokens) -> AnyElement {
    let row = |(code, text, n): (&str, &'static str, u64)| {
        div()
            .flex()
            .gap(px(8.))
            .text_size(tx(12.))
            .child(div().w(px(36.)).flex_none().child(format!("×{n}")))
            .child(div().flex_1().min_w_0().child(if text.is_empty() {
                code.to_owned()
            } else {
                text.to_owned()
            }))
            .children(
                (!text.is_empty()).then(|| div().text_color(rgb(t.muted)).child(code.to_owned())),
            )
    };
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .p(px(6.))
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(t.line))
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_size(tx(12.))
                .child(y.summary()),
        )
        .children(y.kinds().into_iter().map(row))
        .into_any_element()
}

/// 比對的結果：一句結論，底下一段一列；對不上的那格標紅寫 `SystemC≠Verilog`。
/// 訊號多時左右捲
fn sim_compare(id: &str, v: &Compare, t: &Tokens) -> AnyElement {
    compare_table(id, v, true, t)
}

/// 比對表；`summary` 是要不要先寫一句結論（「自己寫」上面已經有一句了）
pub(super) fn compare_table(id: &str, v: &Compare, summary: bool, t: &Tokens) -> AnyElement {
    let bad = !v.ok || v.bad > 0 || v.total == 0;
    let row = |cells: Vec<(String, bool)>, head: bool| {
        div()
            .flex()
            .flex_none()
            .gap(px(8.))
            .children(cells.into_iter().map(move |(x, bad)| {
                div()
                    .w(px(64.))
                    .flex_none()
                    .truncate()
                    .when(head, |d| d.text_color(rgb(t.muted)))
                    .when(bad, |d| {
                        d.text_color(rgb(t.warn)).font_weight(FontWeight::MEDIUM)
                    })
                    .child(x)
            }))
    };
    let head = v.head().into_iter().map(|h| (h, false)).collect();
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .p(px(6.))
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(t.line))
        .text_size(tx(12.))
        .when(summary, |d| {
            d.child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .when(bad, |d| d.text_color(rgb(t.warn)))
                    .child(v.summary()),
            )
        })
        .children((v.bad > 0).then(|| {
            div()
                .text_color(rgb(t.muted))
                .child(format!("標紅的：左邊是 {}，右邊是 {}", v.left, v.right))
        }))
        .children((!v.rows.is_empty()).then(|| {
            div()
                .id(SharedString::from(format!("sim-compare-{id}")))
                .max_h(px(220.))
                .overflow_scroll()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(row(head, true))
                .children(v.rows.iter().map(|r| row(v.cells(r), false)))
        }))
        .into_any_element()
}

/// 各流程差在哪（滑鼠停在鈕上看）
fn flow_tip(flow: &str) -> &'static str {
    match flow {
        "compare" => "SystemC 模型和 Verilog 跑同一組輸入，自動對答案，不一樣的標出來",
        "systemc" => "SystemC：把 C++ 寫的行為模型編起來跑，看它的波形，再跟 RTL 的比",
        "icarus" => "Icarus：幾乎不用等就開跑，小設計、先試用這個",
        "verilator" => "Verilator：先編成程式再跑，第一次要等編譯，大設計、長時間模擬比較快",
        "yosys" => {
            "Yosys：不跑模擬，把設計合成成電路，畫出電路圖，看用了幾個加法器、多工器、正反器"
        }
        "spice" => "ngspice：算電晶體真正的電壓怎麼爬上去、掉下來，量上升、下降和延遲",
        _ => "送這個設計去跑",
    }
}
