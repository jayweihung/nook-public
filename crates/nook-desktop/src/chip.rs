//! 晶片（#680）：開本機的波形檔（.vcd .fst .ghw，7a）、GDS 版圖（.gds，7d）、xschem 電路圖（.sch，7e），副檔名決定用哪種檢視。
//! 讀檔和算畫面在 nook_core（wave、gds、sch），畫在 nook-draw 的同名模組；core 不依賴 nook-draw，這裡一對一換型別。
//! 讀檔、算畫面都在背景執行緒：Wave 放在 Arc<Mutex<…>>，畫面執行緒只拿抄出來的訊號樹和算好的 WaveView。
//! 操作：滾輪以滑鼠那裡為中心縮放、拖曳平移、「全部」縮回整張；波形點一下放游標，電路圖滑鼠停在元件上看名字和參數。
//! 左欄上面的「模擬」（chip/sim.rs）送家裡的 worker 跑，完成的波形下載到快取，再走同一條 chip_open 打開。
//! 底下的「範例」（chip/examples.rs）：教學案例整包下載到快取，同一條 chip_open 打開，有設計的可以直接送模擬。
//! 原始碼（chip/src.rs）：模擬的設計的 .v／.sv 存到快取一樣走 chip_open；主控台點錯誤那行跳過去。

mod board;
mod circuit;
mod decode;
mod examples;
mod flow;
mod gds;
pub(crate) mod journey;
mod lab;
mod leaf;
mod map;
mod mine;
mod play;
mod sch;
mod scope;
mod sim;
mod src;
mod sweep;
mod tabs;
mod trig;
mod write;

use examples::{explain, para, part};
pub(crate) use lab::tasks_view;
pub(crate) use leaf::{Prose, WIDE};

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Disableable, Icon, Selectable, Sizable};
use gpui_kit::{
    canvas, div, prelude::*, rgb, AnyElement, App, Bounds, Context, FontWeight, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathPromptOptions, Pixels, Point, RenderImage,
    ScrollEvent, SharedString, Window,
};
use nook_core::spot::InChip;
use nook_core::wave::{self as cw, Module, Radix, Scale, SigId, Wave};
use nook_draw::chip_theme;
use nook_draw::wave as dw;

use crate::theme::{px, tx, unpx, zoom, Tokens};
use crate::{split, ui, Root};

/// 拖超過這麼多像素才算拖曳（不然是點一下放游標）
const DRAG_PX: f32 = 3.;
/// 內容區窄於這個：開了檔就收起左邊的清單（開檔、模擬、範例），按「返回」回去
const SIDE_MIN_W: f32 = 1000.;
/// 還沒開檔時右邊放範例卡，這麼寬就放得下清單和一欄卡
const CARDS_MIN_W: f32 = 640.;
/// 內容區窄於這個：訊號樹（圖層、同設計的檔）不跟圖並排，改成上面一顆鈕切換
const LEFT_MIN_W: f32 = 720.;
/// 波形下面的「看哪裡」最少這麼高、波形最少留幾列（兩個都放不下就不寫，「說明」分頁還有）；一行字最寬
const LOOK_MIN_H: f32 = 110.;
const LOOK_ROWS: f64 = 5.;
const LOOK_W: f32 = 720.;

#[derive(Default)]
pub(crate) struct Chip {
    /// 這次執行開過的檔，新的在前
    files: Vec<PathBuf>,
    cur: Option<Doc>,
    /// 「返回」：換到別的檔之前看的那些，最近的在後；空了再按回晶片首頁
    back: Vec<PathBuf>,
    /// 這次讀檔是按「返回」來的：讀好不再把現在這個記進 back
    backing: bool,
    /// 分頁停在「說明」（波形的範例說明和操作說明、原始碼的語法說明）；開別的檔回主畫面
    about: bool,
    /// 「從原理推」：蓋在說明的位置上（`about` 也是開著的）
    leaf: leaf::Page,
    /// 窄視窗：訊號樹（圖層、檔案）蓋在圖的位置上
    left_open: bool,
    /// 讀不了的原因
    note: Option<SharedString>,
    loading: bool,
    /// 畫圖那塊在視窗的位置（上一幀量的）
    area: Rc<Cell<Bounds<Pixels>>>,
    /// 波形下面空出來的那塊（上一幀量的）：夠高才寫「看哪裡」
    room: Rc<Cell<Bounds<Pixels>>>,
    drag: Option<Drag>,
    /// 開著的波形他自己排過（勾的訊號、進位、書籤），還沒存成視圖
    own: bool,
    /// 背景正在算一次；算的時候又動了就記 dirty，算完再算一次
    busy: bool,
    dirty: bool,
    /// Shift＋滾輪還沒滿一列的那點（觸控板一次只送幾個像素）
    acc: f32,
    sim: sim::Sim,
    ex: examples::Examples,
    /// 晶片全圖（#1452）
    map: map::Panel,
    /// 實驗桌（#1452）
    lab: lab::Panel,
    /// 我的晶片（#1452）
    mine: mine::Panel,
    trig: trig::Panel,
    dec: decode::Panel,
    board: board::Panel,
    sweep: sweep::Panel,
    /// 自己寫 Verilog 跟標準答案比（#1194）
    write: write::Panel,
    /// 一顆晶片的旅程（#1148）
    pub(crate) jr: journey::Panel,
    /// 模擬結果、範例的檔在快取裡叫 wave.fst 這種名字：記下好認的標題（adder · Icarus · 12/19 21:43）
    titles: HashMap<PathBuf, SharedString>,
    /// 打開後要指到哪裡：原始碼亮哪一行（主控台點錯誤）、波形的哪一刻和哪條訊號（原始碼點訊號名、
    /// Natasha 的連結）。讀好的是這個檔才算
    goto: Option<(PathBuf, InChip)>,
    /// 從電路圖跳去看原始碼時留著的那張：回來還在原本那層、那個位置
    sch_kept: Option<Box<sch::Sch>>,
    /// 原始碼的捲動（Doc 要在背景執行緒建，捲動把手不能放在 Src 裡）
    src_scroll: gpui_kit::UniformListScrollHandle,
    /// 原始碼畫面上那幾行排好的字（滑鼠拖選換成第幾個字用；不能送到背景執行緒，跟捲動一樣放這裡）
    src_shown: src::Shown,
    /// 版圖正貼在畫面上的那張圖：換新的、換檔、關檔時從顯示卡放掉舊的
    gds_img: Option<Arc<RenderImage>>,
}

impl Chip {
    /// 左欄、上方顯示的名字：有標題用標題，沒有用檔名
    fn title(&self, p: &Path) -> String {
        self.titles
            .get(p)
            .map_or_else(|| file_name(p), |t| t.to_string())
    }
}

/// 開著的檔
enum Doc {
    Wave(Box<Opened>),
    Gds(gds::Gds),
    Sch(Box<sch::Sch>),
    Src(src::Src),
    Scope(Box<scope::Scope>),
}

impl Doc {
    fn path(&self) -> &Path {
        match self {
            Doc::Wave(o) => &o.path,
            Doc::Gds(g) => &g.path,
            Doc::Sch(s) => &s.path,
            Doc::Src(s) => &s.path,
            Doc::Scope(s) => &s.path,
        }
    }
}

impl Chip {
    fn wave_mut(&mut self) -> Option<&mut Opened> {
        match self.cur.as_mut() {
            Some(Doc::Wave(o)) => Some(o),
            _ => None,
        }
    }
}

struct Drag {
    /// 按下去的地方（視窗座標）
    at: Point<Pixels>,
    moved: bool,
    /// 按下去那時的畫面：從這裡加拖的距離，不會越拖越歪
    from: Start,
}

enum Start {
    Wave((u64, u64)),
    /// 在名字欄按下去：拖上拖下換這個訊號的順序
    Row(SigId),
    /// 版圖 Shift＋按下去的地方（畫面座標）：拖到哪量到哪
    Ruler((f64, f64)),
    Gds(nook_core::gds::Rect),
    Sch(nook_core::sch::Camera),
    Scope((f64, f64)),
}

/// 收的副檔名（.gds.gz core 不收）
const EXTS: &str = ".vcd、.fst、.ghw、.gds、.sch、.v、.sv";

struct Opened {
    path: PathBuf,
    wave: Arc<Mutex<Wave>>,
    tree: Vec<Module>,
    range: (u64, u64),
    /// 沒放游標時看哪一刻：重設完、板子上都有值的那一刻（`board::start`）
    start: u64,
    scale: Option<Scale>,
    picked: Vec<SigId>,
    win: (u64, u64),
    cursor: Option<u64>,
    /// Shift＋點放的第二條游標，量兩條之間的時間差
    cursor2: Option<u64>,
    /// 每個訊號自己的進位（沒記的是十六進位）
    radix: HashMap<SigId, Radix>,
    /// 選起來的那列：←→ 跳它的變化、R 換它的進位、Shift＋↑↓ 搬它
    sel: Option<SigId>,
    /// 書籤（按 M 在游標那裡加），照時間排
    marks: Vec<u64>,
    /// 觸發的條件，全部成立才停；一條訊號一個（chip/trig.rs）
    trigs: Vec<cw::Trig>,
    /// 協定翻譯（chip/decode.rs）
    dec: decode::Decode,
    /// 會亮的板子（chip/board.rs）：接了哪些零件、游標那一刻各是什麼值；接不出來是空的
    slots: Vec<nook_core::board::Slot>,
    /// 狀態圖（#1121）；範例沒給、這個檔接不上是 None
    machine: Option<nook_core::fsm::Machine>,
    lit: Vec<String>,
    view: Option<dw::WaveView>,
    /// view 最下面幾列是翻譯出來的，不是勾的訊號
    extra: usize,
    /// 波形那塊最上面是第幾個勾選的訊號（只算看得到的列）
    top: usize,
    /// view 是照多寬、多高（CSS 像素）算的
    view_w: f32,
    view_h: f32,
}

impl Opened {
    /// 板子、狀態圖看的那一刻
    fn now(&self) -> u64 {
        self.cursor.unwrap_or(self.start)
    }

    fn rx(&self, id: SigId) -> Radix {
        self.radix.get(&id).copied().unwrap_or_default()
    }

    /// 指到那一刻、那條訊號：游標放過去、訊號加進來選起來。回找不到的那句
    fn point(&mut self, at: &cw::Point) -> Option<String> {
        let (t, sig, miss) = at.find(&self.tree, self.scale, self.range);
        if let Some(t) = t {
            self.cursor = Some(t);
            self.win = cw::show(self.win, t, self.range);
        }
        if let Some(id) = sig {
            if !self.picked.contains(&id) {
                self.picked.push(id);
            }
            self.sel = Some(id);
        }
        miss
    }

    /// 給 Natasha 的內容：勾著的訊號在畫面這段怎麼變。只有送出一句話時才算；檔讀壞了就不帶。
    /// `place` 是設計名、檔名
    fn tell(&self, place: (&str, &str), max: usize) -> Option<String> {
        let radix: Vec<Radix> = self.picked.iter().map(|&i| self.rx(i)).collect();
        let mut w = self.wave.lock().ok()?;
        let (win, c) = (self.win, (self.cursor, self.cursor2));
        nook_core::chip_text::wave(&mut w, place, &self.picked, &radix, win, c, max).ok()
    }

    /// 訊號的完整路徑（`Top.dut.count`），對原始碼用
    fn path_of(&self, id: SigId) -> Option<String> {
        self.tree.iter().find_map(|m| {
            let s = m.signals.iter().find(|s| s.id == id)?;
            Some(if m.path.is_empty() {
                s.name.clone()
            } else {
                format!("{}.{}", m.path, s.name)
            })
        })
    }

    /// 訊號名字（狀態列寫選了誰）
    fn name(&self, id: SigId) -> Option<&str> {
        (self.tree.iter())
            .flat_map(|m| &m.signals)
            .find(|s| s.id == id)
            .map(|s| s.name.as_str())
    }

    /// 選起來的那列不在畫面上就捲過去（`fit` 是放得下幾列）
    fn reveal(&mut self, fit: usize) {
        let Some(i) = self
            .sel
            .and_then(|s| self.picked.iter().position(|&p| p == s))
        else {
            return;
        };
        if i < self.top {
            self.top = i;
        } else if fit > 0 && i >= self.top + fit {
            self.top = i + 1 - fit;
        }
    }

    /// 選起來那條在畫面上是第幾列（捲出畫面就 None）
    fn sel_row(&self) -> Option<usize> {
        let i = self.picked.iter().position(|&p| Some(p) == self.sel)?;
        let r = i.checked_sub(self.top)?;
        (r + self.extra < self.view.as_ref()?.rows.len()).then_some(r)
    }

    /// 名字欄第 y 像素是哪個訊號
    fn row_sig(&self, y: f64) -> Option<SigId> {
        let v = self.view.as_ref()?;
        let r = v.row_at(y).filter(|r| r + self.extra < v.rows.len())?;
        self.picked.get(self.top + r).copied()
    }
}

/// 勾選框：勾了是主色方塊裡一個勾（預設圖示集沒有 square-check，用它會什麼都不畫）
fn tick(on: bool, t: &Tokens) -> gpui_kit::Div {
    let d = div()
        .flex_none()
        .size(px(14.))
        .rounded(px(3.))
        .flex()
        .items_center()
        .justify_center();
    if on {
        d.bg(rgb(t.accent))
            .text_color(rgb(t.bg))
            .child(Icon::new(Lucide::Check).size(px(11.)))
    } else {
        d.border_1().border_color(rgb(t.muted))
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map_or_else(
        || p.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// 滑鼠位置換成畫圖那塊裡的 CSS 像素 (x, y)，和那塊的寬、高
pub(crate) fn local(area: &Cell<Bounds<Pixels>>, at: Point<Pixels>) -> (f64, f64, f64, f64) {
    let b = area.get();
    (
        f64::from(unpx(at.x - b.origin.x)),
        f64::from(unpx(at.y - b.origin.y)),
        f64::from(unpx(b.size.width)),
        f64::from(unpx(b.size.height)),
    )
}

/// 畫圖那塊：量位置存進 area（大小變了下一幀重畫，讓 prepare 照新大小算），再畫
pub(crate) fn surface(
    area: Rc<Cell<Bounds<Pixels>>>,
    paint: impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b, _, window, cx| {
            let old = area.get().size;
            if (unpx(b.size.width) - unpx(old.width)).abs() > 0.5
                || (unpx(b.size.height) - unpx(old.height)).abs() > 0.5
            {
                window.on_next_frame(|w, _| w.refresh());
            }
            area.set(b);
            paint(b, window, cx);
        },
    )
    .size_full()
}

/// core 的結果換成 nook-draw 的型別（欄位一樣）
fn to_draw(v: cw::WaveView) -> dw::WaveView {
    let val = |v: cw::Val| match v {
        cw::Val::Bit(b) => dw::Val::Bit(b),
        cw::Val::X => dw::Val::X,
        cw::Val::Z => dw::Val::Z,
        cw::Val::Bus(s) => dw::Val::Bus(s),
        cw::Val::Text(s) => dw::Val::Text(s),
        cw::Val::Dense => dw::Val::Dense,
    };
    dw::WaveView {
        t0: v.t0,
        t1: v.t1,
        unit: v.unit,
        cursor: v.cursor,
        cursor2: None,
        // 選取、書籤畫的時候才放（不用重算段）
        sel: None,
        marks: Vec::new(),
        rows: (v.rows.into_iter())
            .map(|r| dw::Row {
                name: r.name,
                width: r.width,
                value: r.value,
                segs: (r.segs.into_iter())
                    .map(|s| dw::Seg {
                        t0: s.t0,
                        t1: s.t1,
                        v: val(s.v),
                    })
                    .collect(),
            })
            .collect(),
    }
}

impl Root {
    /// 「開檔」：系統的開檔對話框（沒有副檔名篩選，選了照副檔名擋）
    fn chip_pick(&mut self, cx: &mut Context<Self>) {
        let Some(doing) = crate::swap::picker() else {
            return;
        };
        let got = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("開檔".into()),
        });
        cx.spawn(async move |this, cx| {
            let _doing = doing;
            let Ok(Ok(Some(paths))) = got.await else {
                return;
            };
            if let Some(p) = paths.into_iter().next() {
                let _ = this.update(cx, |r, cx| r.chip_open(p, cx));
            }
        })
        .detach();
    }

    /// 開著這台的檔、在讀檔、在改數值、在寫、在答動手題，或在十二站那頁（重開回不去）（swap.rs）
    pub(crate) fn chip_half(&self) -> bool {
        let c = &self.chip;
        self.chip_local().is_some()
            || c.loading
            || c.sweep.on
            || c.write.on
            || c.jr.open
            || c.jr.drill_on
    }

    /// 切到別頁也還在、重開就沒了的：波形排過、撥過開關或旋鈕、擺過元件、在等模擬或比對、答案沒送成（swap.rs）
    pub(crate) fn chip_kept(&self) -> bool {
        let c = &self.chip;
        // 觸發、翻譯不在視圖裡，設了就算
        let set =
            matches!(&c.cur, Some(Doc::Wave(o)) if !o.trigs.is_empty() || o.dec.proto.is_some());
        c.own
            || set
            || c.board.play.now.as_ref().is_some_and(|p| p.half())
            || c.sweep.now.as_ref().is_some_and(|s| s.1.touched())
            || c.write.now.as_ref().is_some_and(|w| w.busy())
            || c.jr.place.is_some()
            || c.jr.unsent()
            || c.sim.waits()
    }

    /// 開著的檔
    pub(crate) fn chip_path(&self) -> Option<PathBuf> {
        self.chip.cur.as_ref().map(|d| d.path().to_owned())
    }

    /// 背景讀檔，照副檔名分給波形、版圖、電路圖；好了換成這個檔（勾選、縮放從頭來）
    pub(crate) fn chip_open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.chip.loading {
            return;
        }
        self.ex_follow(&path, cx);
        if let Some(s) = self.chip.sch_kept.take_if(|s| s.path == path) {
            return self.chip_loaded(Ok(Doc::Sch(s)), cx);
        }
        let ext = (path.extension().and_then(|e| e.to_str()))
            .unwrap_or("")
            .to_ascii_lowercase();
        match ext.as_str() {
            "gds" => return self.chip_open_gds(path, cx),
            "sch" | "spice" => return self.chip_open_sch(path, cx),
            // Yosys 合成的網表（sim_sch）；其他 .json 不收
            "json" if nook_core::eda::is_net(&file_name(&path)) => {
                return self.chip_open_sch(path, cx)
            }
            // 模擬機跑的示波器存在快取裡的（sim_scope）
            "scope" => return self.chip_open_scope(path, cx),
            e if nook_core::eda::SRC_EXTS.contains(&e)
                || nook_core::eda::MODEL_EXTS.contains(&e) =>
            {
                return self.chip_open_src(path, cx)
            }
            "vcd" | "fst" | "ghw" => {}
            _ => {
                self.chip.note = Some(format!("{}：只收 {EXTS}", file_name(&path)).into());
                cx.notify();
                return;
            }
        }
        self.chip_loading(cx);
        // 範例自己說好的板子、狀態圖
        let ex = self.ex_of(&path);
        let said = ex.and_then(|x| x.board_for(&file_name(&path)));
        let fsm = ex.and_then(|x| x.fsm_for(&file_name(&path)));
        let look = (self.ex_here(&path)).map_or_else(String::new, |x| x.look_at.clone());
        cx.spawn(async move |this, cx| {
            let p = path.clone();
            let got = cx
                .background_executor()
                .spawn(async move {
                    let name = file_name(&p);
                    Wave::open(&p)
                        .map_err(|e| format!("{name}：{e}"))
                        .map(|mut w| {
                            let (tree, range, scale) = (w.tree().to_vec(), w.range(), w.scale());
                            let slots = nook_core::board::slots(&w, &name, said.as_ref());
                            let first = nook_core::board::first_rows(&w, &slots, &look);
                            let machine = (fsm.as_ref())
                                .and_then(|f| nook_core::fsm::Machine::load(&mut w, &name, f));
                            let start = nook_core::board::start(&mut w, &slots, range);
                            (w, tree, range, start, scale, slots, first, machine)
                        })
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                let got = got.map(|(w, tree, range, start, scale, slots, first, machine)| {
                    // 這個設計存過視圖：照它勾、設進位、回到那段時間；不然先勾最上層有訊號的模組前幾條
                    let kept = r.play_kept(&path);
                    let saved = (kept.as_ref().or(r.sim_view_for(&path)))
                        .map(|v| v.apply(&tree, scale, range));
                    let saved = saved.filter(|a| !a.signals.is_empty() || a.time.is_some());
                    let picked: Vec<SigId> = match &saved {
                        Some(a) if !a.signals.is_empty() => a.signals.iter().map(|s| s.0).collect(),
                        _ => first,
                    };
                    if let Some(n) = saved.as_ref().map(|a| a.missing).filter(|&n| n > 0) {
                        r.chip.note = Some(format!("存的視圖有 {n} 條訊號這次的波形裡沒有").into());
                    }
                    let radix: HashMap<SigId, Radix> = (saved.iter())
                        .flat_map(|a| &a.signals)
                        .filter(|s| s.1 != Radix::Hex)
                        .copied()
                        .collect();
                    let time = saved.and_then(|a| a.time);
                    let mut o = Opened {
                        path,
                        wave: Arc::new(Mutex::new(w)),
                        tree,
                        range,
                        start,
                        scale,
                        picked,
                        win: time
                            .as_ref()
                            .map_or_else(|| cw::full_window(range), |t| t.win),
                        cursor: time.as_ref().and_then(|t| t.cursor),
                        cursor2: time.as_ref().and_then(|t| t.cursor2),
                        radix,
                        sel: None,
                        marks: time.map(|t| t.marks).unwrap_or_default(),
                        trigs: Vec::new(),
                        dec: decode::Decode::default(),
                        slots,
                        machine,
                        lit: Vec::new(),
                        view: None,
                        extra: 0,
                        top: 0,
                        view_w: 0.,
                        view_h: 0.,
                    };
                    if let Some((p, InChip::Wave(at))) = r.chip.goto.take() {
                        if p == o.path {
                            if let Some(n) = o.point(&at) {
                                r.chip.note = Some(n.into());
                            }
                        }
                    }
                    Doc::Wave(Box::new(o))
                });
                r.chip_loaded(got, cx);
            });
        })
        .detach();
    }

    /// 打開波形（開著就不重讀），指到那一刻、那條訊號
    pub(super) fn chip_point(&mut self, wave: PathBuf, at: cw::Point, cx: &mut Context<Self>) {
        if let Some(Doc::Wave(o)) = self.chip.cur.as_mut().filter(|d| d.path() == wave) {
            self.chip.note = o.point(&at).map(Into::into);
            self.chip.about = false;
            return self.chip_changed(cx);
        }
        self.chip.goto = Some((wave.clone(), InChip::Wave(at)));
        self.chip_open(wave, cx);
    }

    fn chip_loading(&mut self, cx: &mut Context<Self>) {
        self.chip.loading = true;
        self.chip.note = None;
        cx.notify();
    }

    /// 背景讀完：成功就換成這個檔、放到開過的最前面；失敗寫 core 回的那句
    fn chip_loaded(&mut self, got: Result<Doc, String>, cx: &mut Context<Self>) {
        let c = &mut self.chip;
        c.loading = false;
        let backing = std::mem::take(&mut c.backing);
        match got {
            Ok(d) => {
                let path = d.path().to_path_buf();
                if let Some(old) = c.cur.as_ref().map(|d| d.path().to_path_buf()) {
                    if !backing && old != path {
                        c.back.retain(|b| *b != old);
                        c.back.push(old);
                    }
                }
                c.back.retain(|b| *b != path);
                c.files.retain(|f| *f != path);
                c.files.insert(0, path);
                c.drag = None;
                c.own = false;
                c.dirty = true;
                c.about = false;
                c.sweep.on = false;
                c.write.on = false;
                let to_src = matches!(d, Doc::Src(_));
                match c.cur.replace(d) {
                    Some(Doc::Sch(s)) if to_src => c.sch_kept = Some(s),
                    _ => c.sch_kept = None,
                }
                self.jr_look(cx);
            }
            Err(e) => c.note = Some(e.into()),
        }
        cx.notify();
    }

    /// 「返回」：回上一個看的檔；沒有了就回晶片首頁
    fn chip_back(&mut self, cx: &mut Context<Self>) {
        if self.chip.loading {
            return;
        }
        match self.chip.back.pop() {
            Some(p) => {
                self.chip.backing = true;
                self.chip_open(p, cx);
            }
            None => {
                self.chip.cur = None;
                self.chip.drag = None;
                self.chip.own = false;
                cx.notify();
            }
        }
    }

    /// 勾、取消勾一個訊號
    fn chip_toggle(&mut self, id: SigId, cx: &mut Context<Self>) {
        let Some(o) = self.chip.wave_mut() else {
            return;
        };
        match o.picked.iter().position(|&i| i == id) {
            Some(i) => {
                o.picked.remove(i);
                if o.sel == Some(id) {
                    o.sel = None;
                }
            }
            None => o.picked.push(id),
        }
        self.chip_owned(cx);
    }

    /// 點模組那行：全勾了就全部取消，不然把沒勾的補上（照樹的順序接在後面）
    fn chip_toggle_module(&mut self, mi: usize, cx: &mut Context<Self>) {
        let Some(o) = self.chip.wave_mut() else {
            return;
        };
        let Some(m) = o.tree.get(mi) else { return };
        let ids: Vec<SigId> = m.signals.iter().map(|s| s.id).collect();
        if ids.iter().all(|i| o.picked.contains(i)) {
            o.picked.retain(|i| !ids.contains(i));
            if o.sel.is_some_and(|s| ids.contains(&s)) {
                o.sel = None;
            }
        } else {
            for i in ids {
                if !o.picked.contains(&i) {
                    o.picked.push(i);
                }
            }
        }
        self.chip_owned(cx);
    }

    /// 他自己動了波形怎麼排：存成視圖之前只在這裡
    fn chip_owned(&mut self, cx: &mut Context<Self>) {
        self.chip.own = true;
        self.chip_changed(cx);
    }

    fn chip_changed(&mut self, cx: &mut Context<Self>) {
        self.chip.dirty = true;
        cx.notify();
    }

    /// 波形那塊放得下幾列
    fn chip_fit(&self) -> usize {
        let h = f64::from(unpx(self.chip.area.get().size.height));
        let extra = match &self.chip.cur {
            Some(Doc::Wave(o)) => o.dec.count(),
            _ => 0,
        };
        (((h - dw::AXIS_H) / dw::ROW_H).floor().max(0.) as usize).saturating_sub(extra)
    }

    /// 跳到上／下一個變化（選起來的那條；沒選就勾的全部）
    fn chip_edge(&mut self, fwd: bool, cx: &mut Context<Self>) {
        let Some(o) = self.chip.wave_mut() else {
            return;
        };
        let ids = match o.sel {
            Some(s) => vec![s],
            None => o.picked.clone(),
        };
        // 沒游標：往後從畫面開頭找、往前從畫面尾巴找
        let from = o.cursor.unwrap_or(if fwd { o.win.0 } else { o.win.1 });
        let none = if fwd {
            "後面沒有變化了"
        } else {
            "前面沒有變化了"
        };
        self.chip_jump(move |w| w.edge(&ids, from, fwd), none, cx);
    }

    /// 在背景找一個時間（算畫面的那份可能正鎖著波形檔），找到就把游標移過去、跑出畫面就捲過去；
    /// 沒有就寫 `none`
    fn chip_jump(
        &mut self,
        find: impl FnOnce(&mut Wave) -> Result<Option<u64>, String> + Send + 'static,
        none: &'static str,
        cx: &mut Context<Self>,
    ) {
        let Some(o) = self.chip.wave_mut() else {
            return;
        };
        let wave = o.wave.clone();
        let mine = wave.clone();
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let mut w = wave
                        .lock()
                        .map_err(|_| "波形檔壞了，請再開一次".to_string())?;
                    find(&mut w)
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                let c = &mut r.chip;
                let Some(o) = c.wave_mut().filter(|o| Arc::ptr_eq(&o.wave, &mine)) else {
                    return;
                };
                let note = match got {
                    Ok(Some(t)) => {
                        o.cursor = Some(t);
                        o.win = cw::show(o.win, t, o.range);
                        None
                    }
                    Ok(None) => Some(none.into()),
                    Err(e) => Some(e.into()),
                };
                c.note = note;
                r.chip_changed(cx);
            });
        })
        .detach();
    }

    /// 選上／下一列（沒選就從最上面那列起）；`shift` 是把選的那列往上／下搬
    fn chip_sel_step(&mut self, down: bool, shift: bool, cx: &mut Context<Self>) {
        let fit = self.chip_fit();
        let Some(o) = self.chip.wave_mut() else {
            return;
        };
        let n = o.picked.len();
        if n == 0 {
            return;
        }
        let at = o.sel.and_then(|s| o.picked.iter().position(|&p| p == s));
        let mut moved = false;
        match (at, shift) {
            (Some(i), true) => {
                let j = if down {
                    (i + 1).min(n - 1)
                } else {
                    i.saturating_sub(1)
                };
                o.picked.swap(i, j);
                moved = i != j;
            }
            (Some(i), false) => {
                let j = if down {
                    (i + 1).min(n - 1)
                } else {
                    i.saturating_sub(1)
                };
                o.sel = Some(o.picked[j]);
            }
            (None, _) => o.sel = Some(o.picked[o.top.min(n - 1)]),
        }
        o.reveal(fit);
        self.chip.own |= moved;
        self.chip_changed(cx);
    }

    /// 換選起來那列的進位；沒選就勾的全部一起換（照第一個匯流排的下一種）
    fn chip_radix(&mut self, cx: &mut Context<Self>) {
        let Some(o) = self.chip.wave_mut() else {
            return;
        };
        let ids = match o.sel {
            Some(s) => vec![s],
            None => o.picked.clone(),
        };
        let next = ids.first().map_or(Radix::Hex, |&i| o.rx(i)).next();
        for i in ids {
            o.radix.insert(i, next);
        }
        self.chip_owned(cx);
    }

    /// 書籤：游標那裡沒有就加一個，有就拿掉
    fn chip_mark(&mut self, cx: &mut Context<Self>) {
        let Some(o) = self.chip.wave_mut() else {
            return;
        };
        let Some(t) = o.cursor else {
            self.chip.note = Some("先點一下波形放游標，再按 M 在那裡加書籤".into());
            cx.notify();
            return;
        };
        match o.marks.binary_search(&t) {
            Ok(i) => {
                o.marks.remove(i);
            }
            Err(i) => o.marks.insert(i, t),
        }
        self.chip_owned(cx);
    }

    /// 縮放鍵：波形以游標（沒有就畫面中間）為中心，版圖、電路圖以畫面中間
    fn chip_zoom_key(&mut self, zoom_in: bool, cx: &mut Context<Self>) {
        let up = if zoom_in { 2. } else { 0.5 };
        let size = self.chip.area.get().size;
        let (w, h) = (f64::from(unpx(size.width)), f64::from(unpx(size.height)));
        match self.chip.cur.as_mut() {
            Some(Doc::Wave(o)) => {
                let at = o.cursor.unwrap_or(o.win.0 + (o.win.1 - o.win.0) / 2);
                o.win = cw::zoom(o.win, at, 1. / up, o.range);
            }
            Some(Doc::Gds(g)) => {
                let Some(win) = g.win else { return };
                g.win = Some(win.zoom_at(w as u32, h as u32, w / 2., h / 2., up));
            }
            Some(Doc::Sch(s)) => {
                let Some(cam) = s.cam.as_mut() else { return };
                s.doc.zoom(cam, up, (w / 2., h / 2.), (w, h));
            }
            Some(Doc::Scope(s)) => s.zoom(up, None),
            Some(Doc::Src(_)) | None => return,
        }
        self.chip_changed(cx);
    }

    /// 「全部」：縮回整張
    fn chip_fit_all(&mut self, cx: &mut Context<Self>) {
        let size = self.chip.area.get().size;
        let (w, h) = (f64::from(unpx(size.width)), f64::from(unpx(size.height)));
        match self.chip.cur.as_mut() {
            Some(Doc::Wave(o)) => o.win = cw::full_window(o.range),
            Some(Doc::Gds(g)) => g.fit(w, h),
            Some(Doc::Sch(s)) => s.whole(w, h),
            Some(Doc::Scope(s)) => s.fit(),
            Some(Doc::Src(_)) | None => return,
        }
        self.chip_changed(cx);
    }

    /// 晶片頁的快捷鍵（同 GTKWave／Surfer 的習慣）：F 全部、+ − 縮放、← → 跳變化、↑ ↓ 選列、
    /// Shift＋↑ ↓ 搬列、R 換進位、M 書籤、T 觸發、N／Shift＋N 找下一次／上一次、S 存視圖（#719 ⑤）、G 宣告、D 驅動（#719 ③）、Delete 拿掉這列、Esc 收第二條游標／取消選取
    /// Tab／Shift＋Tab 換分頁；輸入框裡的 Tab 不動。攔下了回 true
    pub(crate) fn chip_tab_key(
        &mut self,
        k: &gpui_kit::Keystroke,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = k.modifiers;
        if k.key != "tab"
            || self.section != crate::Section::Chip
            || self.chip.cur.is_none()
            || m.control
            || m.platform
            || m.alt
            || self.palette.is_some()
            || ui::typing(window)
        {
            return false;
        }
        self.chip_tab_step(m.shift, cx)
    }

    /// 原始碼的「複製」：選的行，沒選就整個檔
    fn chip_copy_src(&mut self, cx: &mut Context<Self>) {
        let Some(Doc::Src(s)) = self.chip.cur.as_mut() else {
            return;
        };
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(s.copy()));
        cx.notify();
    }

    pub(crate) fn chip_key(
        &mut self,
        ev: &gpui_kit::KeyDownEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let m = ev.keystroke.modifiers;
        // ⌘C（Windows、Linux 是 Ctrl+C）：原始碼複製選的行，沒選就整個檔
        let cmd = if cfg!(target_os = "macos") {
            m.platform && !m.control
        } else {
            m.control && !m.platform
        };
        if cmd
            && !m.alt
            && !m.shift
            && ev.keystroke.key == "c"
            && self.section == crate::Section::Chip
            && !self.chip.about
            && self.sweeping().is_none()
            && self.writing().is_none()
            && matches!(self.chip.cur, Some(Doc::Src(_)))
            && !ui::typing(window)
        {
            self.chip_copy_src(cx);
            cx.stop_propagation();
            return;
        }
        if self.section == crate::Section::Chip && self.lab_on() && !ui::typing(window) {
            let key = ev.keystroke.key.as_str();
            let bare = !(m.control || m.platform || m.alt || m.shift);
            let used = if cmd && !m.alt && !m.shift && key == "z" {
                self.lab_undo(cx);
                true
            } else {
                bare && self.lab_key(key, cx)
            };
            if used {
                cx.stop_propagation();
                return;
            }
        }
        if self.section != crate::Section::Chip
            || self.chip.cur.is_none()
            || m.control
            || m.platform
            || m.alt
            || ui::typing(window)
        {
            return;
        }
        // 說明分頁：波形、版圖的鍵都不動，Esc 回主畫面
        let own = self.chip.sweep.on && self.sweeping().is_some() || self.writing().is_some();
        if self.chip.about || own {
            if ev.keystroke.key != "escape" {
                return;
            }
            // 說明蓋在「改數值」「自己寫」上面：先收說明
            if !std::mem::take(&mut self.chip.about) {
                self.chip.sweep.on = false;
                self.chip.write.on = false;
            }
            cx.notify();
            cx.stop_propagation();
            return;
        }
        let wave = matches!(self.chip.cur, Some(Doc::Wave(_)));
        match ev.keystroke.key.as_str() {
            "f" => self.chip_fit_all(cx),
            "=" | "+" => self.chip_zoom_key(true, cx),
            "-" => self.chip_zoom_key(false, cx),
            "left" if wave => self.chip_edge(false, cx),
            "right" if wave => self.chip_edge(true, cx),
            "up" if wave => self.chip_sel_step(false, m.shift, cx),
            "down" if wave => self.chip_sel_step(true, m.shift, cx),
            "r" if wave => self.chip_radix(cx),
            "m" if wave => self.chip_mark(cx),
            "t" if wave => self.trig_toggle(cx),
            "n" if wave => self.trig_find(!m.shift, cx),
            "s" if wave => self.sim_save_view(cx),
            "g" if wave => self.sim_trace(false, cx),
            "d" if wave => self.sim_trace(true, cx),
            "delete" | "backspace" if wave => {
                let Some(o) = self.chip.wave_mut() else {
                    return;
                };
                let Some(s) = o.sel.take() else { return };
                o.picked.retain(|&p| p != s);
                self.chip_owned(cx);
            }
            // 版圖收尺規、電路圖取消選的網路、元件、示波器收游標
            "escape" if !wave => {
                let had = match self.chip.cur.as_mut() {
                    Some(Doc::Gds(g)) => g.ruler.take().is_some(),
                    Some(Doc::Sch(s)) => s.clear(),
                    Some(Doc::Scope(s)) => s.clear(),
                    _ => false,
                };
                if !had {
                    return;
                }
                cx.notify();
            }
            "escape" if wave => {
                let Some(o) = self.chip.wave_mut() else {
                    return;
                };
                if o.cursor2.take().is_none() {
                    o.sel = None;
                }
                self.chip_changed(cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// 每次畫之前：照開的檔看要不要在背景重算畫面
    pub(crate) fn chip_prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sim_prepare(cx);
        self.ex_prepare(window, cx);
        self.jr_prepare(journey::Jr::Chip, window, cx);
        self.trig_prepare(window, cx);
        self.dec_prepare(window, cx);
        self.sweep_prepare(window, cx);
        self.write_prepare(window, cx);
        self.mychip_prepare(window, cx);
        self.chip_swap_gds(window);
        match self.chip.cur {
            Some(Doc::Wave(_)) => self.chip_prepare_wave(cx),
            Some(Doc::Gds(_)) => self.chip_prepare_gds(window, cx),
            Some(Doc::Sch(_)) => self.chip_prepare_sch(),
            Some(Doc::Src(_) | Doc::Scope(_)) | None => {}
        }
    }

    /// 勾選、時間窗、游標動過，或波形那塊寬度變了，就在背景重算一次 WaveView
    fn chip_prepare_wave(&mut self, cx: &mut Context<Self>) {
        let size = self.chip.area.get().size;
        let (w, h) = (unpx(size.width), unpx(size.height));
        let names = dw::set_label_w(self.pane_set(&split::WAVE_NAMES));
        let c = &mut self.chip;
        c.dirty |= names;
        let Some(Doc::Wave(o)) = c.cur.as_mut() else {
            return;
        };
        let resized = (o.view_w - w).abs() > 0.5 || (o.view_h - h).abs() > 0.5;
        if c.busy || w <= 0. || !(c.dirty || resized) {
            return;
        }
        c.busy = true;
        c.dirty = false;
        // 只算放得下的那幾列；翻譯的列固定在最下面
        let (dec, scale) = (o.dec.done(), o.scale);
        let fit = ((f64::from(h) - dw::AXIS_H) / dw::ROW_H).floor().max(0.) as usize;
        let fit = fit.saturating_sub(o.dec.count());
        let rows = cw::visible(o.picked.len(), o.top, fit);
        o.top = rows.start;
        let ids = o.picked[rows].to_vec();
        let radix: Vec<Radix> = ids.iter().map(|i| o.rx(*i)).collect();
        let (wave, win, cursor, cursor2) = (o.wave.clone(), o.win, o.cursor, o.cursor2);
        let (mine, slots) = (wave.clone(), o.slots.clone());
        let lit_at = o.now();
        let plot = (f64::from(w) - dw::label_w(f64::from(w))).max(1.) as u32;
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let mut wave =
                        (wave.lock()).map_err(|_| "波形檔壞了，請再開一次".to_string())?;
                    let mut v = wave.view(&ids, &radix, win, plot, cursor)?;
                    let extra = match (dec, scale) {
                        (Some((d, p)), Some(s)) => d.view(p, s, win, plot, cursor),
                        _ => Vec::new(),
                    };
                    let n = extra.len();
                    v.rows.extend(extra);
                    let v = dw::WaveView {
                        cursor2,
                        ..to_draw(v)
                    };
                    let lit = nook_core::board::values(&mut wave, &slots, lit_at)?;
                    Ok::<_, String>((v, n, lit))
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                let c = &mut r.chip;
                c.busy = false;
                // 算的時候換了檔：丟掉
                if let Some(o) = c.wave_mut().filter(|o| Arc::ptr_eq(&o.wave, &mine)) {
                    match got {
                        Ok((v, extra, lit)) => {
                            o.view = Some(v);
                            o.lit = lit;
                            o.extra = extra;
                            (o.view_w, o.view_h) = (w, h);
                        }
                        Err(e) => c.note = Some(e.into()),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 中間：上面一排（檔名、游標時間、全部），下面波形
    pub(crate) fn chip_view(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let c = &self.chip;
        // 窄視窗：沒開檔只放清單（佔滿），開了檔只放圖
        let least = if c.cur.is_none() {
            CARDS_MIN_W
        } else {
            SIDE_MIN_W
        };
        // 做動手題時清單先讓開：題目和波形要一起看
        let drill = self.drilling().is_some();
        // 實驗桌、我的晶片拿整塊
        let own = self.mychip_on() && c.cur.is_none();
        let lab = self.lab_on() || own;
        let roomy = self.main_w >= least
            && !drill
            && !lab
            && !(c.cur.is_some() && split::folded(split::CHIP_LIST.key));
        let side = div()
            .id("chip-side")
            .map(|d| {
                if roomy {
                    d.flex_none().w(px(self.pane_w(&crate::split::CHIP_LIST)))
                } else {
                    d.flex_1().max_w(px(560.))
                }
            })
            .pb(px(20.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                Button::new("chip-open")
                    .small()
                    .self_start()
                    .icon(Lucide::FolderOpen)
                    .label(if c.loading { "讀取中…" } else { "開檔" })
                    .on_click(cx.listener(|r, _, _, cx| r.chip_pick(cx))),
            )
            .children(
                c.note
                    .clone()
                    .map(|n| div().text_size(tx(13.)).text_color(rgb(t.warn)).child(n)),
            )
            // 右邊放不下時，全圖（還沒有就今天這一站）放在清單最上面
            .children(
                (!roomy && c.cur.is_none())
                    .then(|| {
                        let old = |cx: &mut Context<Self>| {
                            let today = self.jr_today(journey::Jr::Chip, t, cx);
                            div().children(self.cm_bad(t, cx)).children(today)
                        };
                        (self.cm_body(520., t, cx)).unwrap_or_else(|| old(cx))
                    })
                    .map(|d| div().flex_none().mt(px(12.)).child(d)),
            )
            .child(div().mt(px(16.)).child(self.ex_view(roomy, t, cx)))
            .children(self.sim_view(t, cx))
            // 放最下面：多開一個檔就多一列，放上面會把範例和模擬的按鈕往下推
            .children((!c.files.is_empty()).then(|| {
                div()
                    .pt(px(12.))
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child("開過的")
            }))
            .children(c.files.iter().enumerate().map(|(i, f)| {
                let on = c.cur.as_ref().is_some_and(|d| d.path() == f);
                let p = f.clone();
                // flex_none：左欄超出高度（範例展開）時，overflow hidden 的列會被縮到只剩內距、字不見
                div()
                    .id(("chip-file", i))
                    .flex_none()
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .truncate()
                    .text_size(tx(13.))
                    .map(|d| {
                        if on {
                            d.bg(rgb(t.sel)).font_weight(FontWeight::MEDIUM)
                        } else {
                            d.hover(|d| d.bg(rgb(t.hover)))
                        }
                    })
                    // 同一個範例開過兩個檔（模型、波形）時名字一樣，補檔名才分得出來
                    .child(
                        if c.files.iter().any(|o| o != f && c.title(o) == c.title(f)) {
                            format!("{}　{}", c.title(f), file_name(f))
                        } else {
                            c.title(f)
                        },
                    )
                    .on_click(cx.listener(move |r, _, _, cx| {
                        if !r.chip.cur.as_ref().is_some_and(|d| d.path() == p) {
                            r.chip_open(p.clone(), cx);
                        }
                    }))
            }));
        let main = match &c.cur {
            None if own => self.mychip_view(t, cx),
            None if lab => self.lab_view(t, cx),
            None if c.jr.open => {
                (self.jr_view(journey::Jr::Chip, t, cx)).unwrap_or_else(|| div().into_any_element())
            }
            None => {
                let w = self.main_w - self.pane_w(&crate::split::CHIP_LIST) - 14.;
                let list = self.ex_cards(w, t, cx).unwrap_or_else(|| {
                    ui::empty(
                Lucide::Cpu,
                "開一個晶片設計檔，或在左邊選設計送模擬",
                Some(
                    "波形 .vcd、.fst、.ghw（上限 256MB），版圖 .gds（上限 1GB），電路圖 .sch（xschem），原始碼 .v、.sv"
                        .into(),
                ),
                t,
            )
            .into_any_element()
                });
                // 全圖上就有十二站的下一站，上面不再放一塊
                let today = (!self.cm_takes())
                    .then(|| self.jr_today(journey::Jr::Chip, t, cx))
                    .flatten();
                (div().size_full().flex().flex_col().gap(px(16.)))
                    .children(self.cm_bad(t, cx))
                    .children(today)
                    .child(div().flex_1().min_h_0().flex().flex_col().child(list))
                    .into_any_element()
            }
            Some(d) => self.chip_main(d, t, cx),
        };
        let (side, main) = match (roomy, c.cur.is_some() || c.jr.open || lab) {
            (true, _) => (Some(side), Some(main)),
            (false, false) => (Some(side), None),
            (false, true) => (None, Some(main)),
        };
        // 清單和主畫面中間那條可以拖（兩邊都在才有）
        let line = (side.is_some() && main.is_some()).then(|| {
            (div().flex_none().h_full().px(px(14.))).child(self.splitter(
                &crate::split::CHIP_LIST,
                t,
                cx,
            ))
        });
        // 左欄沒畫出來（收起、窄視窗、做動手題）：那行失敗、提示改放主畫面上面
        let note = (c.note.clone().filter(|_| side.is_none())).map(|n| {
            (div().flex_none().pb(px(8.)))
                .text_size(tx(13.))
                .text_color(rgb(t.warn))
                .child(n)
        });
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .children(side.map(|s| crate::ui::apart("pick-chip-list", s)))
            .children(line)
            .children(main.map(|m| {
                (div().flex_1().min_w_0().flex().flex_col())
                    .children(note)
                    .child(m)
            }))
            .into_any_element()
    }

    /// 波形左邊的訊號樹：模組一行，底下的訊號可以勾
    fn chip_tree(&self, o: &Opened, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .children(o.tree.iter().enumerate().map(|(mi, m)| {
                let all =
                    !m.signals.is_empty() && m.signals.iter().all(|s| o.picked.contains(&s.id));
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id(("chip-mod", mi))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .pt(px(8.))
                            .pb(px(2.))
                            .cursor_pointer()
                            .text_size(tx(12.))
                            .text_color(rgb(t.muted))
                            .child(div().flex_1().min_w_0().truncate().child(m.path.clone()))
                            .children((!m.signals.is_empty()).then(|| {
                                div().flex_none().text_color(rgb(t.accent)).child(if all {
                                    "取消全選"
                                } else {
                                    "全選"
                                })
                            }))
                            .on_click(cx.listener(move |r, _, _, cx| r.chip_toggle_module(mi, cx))),
                    )
                    .children(m.signals.iter().map(|s| {
                        let (id, on) = (s.id, o.picked.contains(&s.id));
                        div()
                            .id(("chip-sig", id))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .px(px(6.))
                            .py(px(3.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .text_size(tx(13.))
                            .hover(|d| d.bg(rgb(t.hover)))
                            .child(tick(on, t))
                            .child(div().min_w_0().truncate().child(s.name.clone()))
                            .children((s.width > 1).then(|| {
                                div()
                                    .flex_none()
                                    .text_color(rgb(t.muted))
                                    .child(format!("[{}]", s.width))
                            }))
                            .on_click(cx.listener(move |r, _, _, cx| r.chip_toggle(id, cx)))
                    }))
            }))
            .into_any_element()
    }

    /// 上面一排（返回、標題、切換鈕、全部）；中間左邊訊號樹或圖層、畫圖、右邊範例說明；最下面一行游標讀數和操作提示
    fn chip_main(&self, d: &Doc, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let about = self.chip.about;
        let drill = self.drilling().filter(|_| !about);
        // 要他先猜的題：波形、板子、讀數都先蓋著
        let covered = drill.is_some_and(|d| d.covered(&self.chip.jr.study));
        // 「改數值」拿整塊：主畫面的讀數、鈕、左欄都收起來
        let sweep = self.sweeping().filter(|_| !about);
        // 「自己寫」也拿整塊（動手題開著時不會開）
        let write = self.writing().filter(|_| !about && drill.is_none());
        let bare = about || covered || sweep.is_some() || write.is_some();
        let (info, hint, body) = match d {
            Doc::Wave(o) => (
                {
                    // 狀態列：游標（和第二條、差）、選起來那條的值、畫面這段
                    let f = |t| cw::fmt_time(o.scale, t);
                    let mut parts = match (o.cursor, o.cursor2) {
                        (Some(c), Some(c2)) => vec![format!(
                            "游標 {} · 第二條 {} · 差 {}",
                            f(c),
                            f(c2),
                            f(c.abs_diff(c2))
                        )],
                        (Some(c), None) => vec![format!("游標 {}", f(c))],
                        (None, Some(c2)) => vec![format!("第二條 {}", f(c2))],
                        (None, None) => vec![],
                    };
                    if let Some(name) = o.sel.and_then(|s| o.name(s)) {
                        let v = o
                            .sel_row()
                            .and_then(|i| o.view.as_ref()?.rows.get(i)?.value.clone());
                        parts.push(match v {
                            Some(v) => format!("{name} = {v}"),
                            None => format!("選了 {name}"),
                        });
                    }
                    parts.push(format!("畫面 {} – {}", f(o.win.0), f(o.win.1)));
                    Some(parts.join("　｜　"))
                },
                "←→ 跳變化 · ↑↓ 選列 · Shift＋↑↓ 搬 · R 進位 · M 書籤 · T 觸發 · F 全部 · ＋− 縮放 · Shift＋點第二條",
                if o.picked.is_empty() {
                    ui::empty(Lucide::AudioLines, "勾左邊的訊號，這裡就畫出波形", None, t)
                        .into_any_element()
                } else {
                    self.chip_wave(o, t, cx)
                },
            ),
            Doc::Gds(g) => (
                g.info(),
                "滾輪縮放、拖曳平移、Shift＋拖拉量距離（Esc 收）、左邊勾選開關圖層 · F 全部 · ＋− 縮放",
                self.chip_gds(g, cx),
            ),
            Doc::Sch(s) => (
                s.info(),
                if s.has_src() {
                    "滾輪縮放、拖曳平移 · 點元件或導線選起來，Esc 取消 · 同一個元件再點一次看程式 · F 全部"
                } else {
                    "滾輪縮放、拖曳平移、滑鼠停在元件上看參數、點導線看整個網路（Esc 取消） · F 全部 · ＋− 縮放"
                },
                self.chip_sch(s, t, cx),
            ),
            Doc::Scope(s) => (
                Some(s.info()),
                "滾輪縮放、拖曳平移、點一下放游標看電壓、Shift＋點第二條（Esc 收） · 左邊點一格放大到量的那段 · F 全部 · ＋− 縮放",
                self.chip_scope(s, cx),
            ),
            Doc::Src(s) => (
                Some(s.info()),
                if self.sim_wave_of(&s.path).is_some() {
                    "滑鼠拖選一片字，或點行號選一行、Shift＋點選一段 · 複製或 ⌘C／Ctrl+C 拿走 · 點訊號名到波形加上那條 · 主控台點錯誤那行會跳到這裡 · 左邊換同一個設計的其他檔"
                } else {
                    "滑鼠拖選一片字，或點行號選一行、Shift＋點選一段 · 複製或 ⌘C／Ctrl+C 拿走 · 主控台點錯誤那行會跳到這裡 · 打開這個設計的波形後，點訊號名就到波形加上那條"
                },
                self.chip_src(s, t, cx),
            ),
        };
        // 說明分頁不顯示主畫面的讀數和按鍵（那些鍵在說明分頁不動）
        let (info, hint) = if about {
            (None, "Tab 換分頁 · Esc 回到主畫面")
        } else if let Some(s) = sweep {
            (
                None,
                if s.zooms() {
                    "點旋鈕的格子換數值 · 點一項量測放大到那段 · Tab 換分頁 · Esc 回到主畫面"
                } else {
                    "點旋鈕的格子換數值 · Tab 換分頁 · Esc 回到主畫面"
                },
            )
        } else if write.is_some() {
            (
                None,
                "寫好按「送出」跟標準答案比 · 寫到一半的存在這台 · 點框外再按 Tab 換分頁 · Esc 回到主畫面",
            )
        } else if covered {
            (None, "Tab 換分頁")
        } else {
            // 這個檔不是作者寫的那份：怎麼來的接在讀數後面（#1462）
            let made = (self.ex_of(d.path())).and_then(|x| x.note_of(&file_name(d.path())));
            let v: Vec<_> = info.into_iter().chain(made).collect();
            ((!v.is_empty()).then(|| v.join("　｜　")), hint)
        };
        // 波形畫滿勾的訊號要多高（多一列的空，放得下就不用捲）
        let wave_h = match d {
            Doc::Wave(o) if !o.picked.is_empty() => {
                Some((dw::AXIS_H + (o.picked.len() + o.dec.count() + 1) as f64 * dw::ROW_H) as f32)
            }
            _ => None,
        };
        let left = match d {
            _ if about && !matches!(d, Doc::Src(_)) => None,
            // 動手題的題目放這一邊
            _ if drill.is_some() || sweep.is_some() || write.is_some() => None,
            Doc::Wave(o) => Some(self.chip_tree(o, t, cx)),
            Doc::Gds(g) => Some(self.chip_layers(g, t, cx)),
            Doc::Scope(s) => Some(self.chip_measures(s, t, cx)),
            Doc::Sch(s) => self.chip_points(s, t, cx),
            Doc::Src(s) => self.sim_src_files(&s.path, t, cx),
        };
        // 窄視窗：左欄不並排，按鈕切換成蓋住圖
        let tight = self.main_w < LEFT_MIN_W;
        let left_label = match d {
            Doc::Wave(_) => "訊號",
            Doc::Gds(_) => "圖層",
            Doc::Scope(_) => "量測",
            Doc::Sch(_) => "往回看",
            _ => "檔案",
        };
        let has_left = left.is_some();
        let left = left.filter(|_| tight || !split::folded(split::CHIP_LEFT.key));
        let cover = tight && has_left && self.chip.left_open;
        let line = !tight && left.is_some();
        let left = left.filter(|_| !tight || cover).map(|x| {
            div()
                .id("chip-left")
                .h_full()
                .overflow_y_scroll()
                .map(|d| {
                    if cover {
                        d.flex_1().min_w_0()
                    } else {
                        d.flex_none().w(px(self.pane_w(&crate::split::CHIP_LEFT)))
                    }
                })
                .child(x)
        });
        let back = if self.chip.back.is_empty() {
            "回到晶片首頁"
        } else {
            "回到上一個看的"
        };
        let bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .pb(px(12.))
            .when(self.main_w >= SIDE_MIN_W && drill.is_none(), |d| {
                d.child(split::fold_button(split::CHIP_LIST.key, "範例清單", cx))
            })
            .child(
                Button::new("chip-back")
                    .ghost()
                    .small()
                    .icon(Lucide::ArrowLeft)
                    .label("返回")
                    .tooltip(back)
                    .on_click(cx.listener(|r, _, _, cx| r.chip_back(cx))),
            )
            .child(
                div()
                    .flex_1()
                    // 窄視窗工具列換行時標題至少留一段，不被按鈕擠成零
                    .min_w(px(if tight { 120. } else { 0. }))
                    .truncate()
                    .text_size(tx(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.chip.title(d.path())),
            )
            .children(self.cm_next(d.path(), cx))
            .when(!tight && has_left, |bar| {
                bar.child(split::fold_button(split::CHIP_LEFT.key, left_label, cx))
            })
            .when(tight && has_left, |bar| {
                bar.child(
                    Button::new("chip-left-toggle")
                        .ghost()
                        .small()
                        .icon(if cover {
                            Lucide::AudioLines
                        } else {
                            Lucide::ListChecks
                        })
                        .label(if cover { "回到圖" } else { left_label })
                        .on_click(cx.listener(|r, _, _, cx| {
                            r.chip.left_open = !r.chip.left_open;
                            cx.notify();
                        })),
                )
            })
            .children(match d {
                Doc::Wave(o) if !bare => Some(self.chip_wave_buttons(o, cx)),
                _ => None,
            })
            .children(match d {
                Doc::Sch(s) if !bare => self.chip_sch_buttons(s, cx),
                _ => vec![],
            })
            .when(
                !about && sweep.is_none() && write.is_none() && matches!(d, Doc::Src(_)),
                |bar| {
                    bar.child(
                        Button::new("chip-ask")
                            .ghost()
                            .small()
                            .icon(Lucide::MessageCircle)
                            .label("請 Natasha 解釋")
                            .tooltip("點行號選一行（Shift＋點選一段）就講那附近，沒選講整個檔")
                            .on_click(cx.listener(|r, _, _, cx| r.natasha_explain_chip(cx))),
                    )
                    .child(
                        Button::new("chip-copy")
                            .ghost()
                            .small()
                            .icon(Lucide::Copy)
                            .label("複製")
                            .tooltip(format!("複製選的行，沒選就整個檔（{}C）", crate::MOD))
                            .on_click(cx.listener(|r, _, _, cx| r.chip_copy_src(cx))),
                    )
                },
            )
            .when(!bare && !matches!(d, Doc::Src(_)), |bar| {
                bar.child(
                    Button::new("chip-out")
                        .ghost()
                        .small()
                        .icon(Lucide::Minus)
                        .tooltip("縮小（−）")
                        .on_click(cx.listener(|r, _, _, cx| r.chip_zoom_key(false, cx))),
                )
                .child(
                    Button::new("chip-in")
                        .ghost()
                        .small()
                        .icon(Lucide::Plus)
                        .tooltip("放大（＋）")
                        .on_click(cx.listener(|r, _, _, cx| r.chip_zoom_key(true, cx))),
                )
                .child(
                    Button::new("chip-all")
                        .ghost()
                        .small()
                        .icon(Lucide::Maximize)
                        .label("全部")
                        .tooltip("縮回整張（F）")
                        .on_click(cx.listener(|r, _, _, cx| r.chip_fit_all(cx))),
                )
            });
        let tabs = self.chip_tabs(d, t, cx);
        let below = match d {
            Doc::Wave(o) if !bare && drill.is_none() => {
                wave_h.and_then(|h| self.look_below(o, h, t))
            }
            _ => None,
        };
        let board = match d {
            Doc::Wave(o) if !bare => self.board_view(o, t, cx),
            _ => None,
        };
        let body = if about {
            self.chip_about(d, t, cx)
        } else if let Some(s) = sweep {
            // 題目佔了一邊：曲線在上、旋鈕在下
            self.sweep_view(s, tight || drill.is_some(), t, cx)
        } else if let Some(w) = write {
            self.write_view(w, tight, t, cx)
        } else if let Some(d) = drill.filter(|_| covered) {
            self.jr_cover(d, t, cx)
        } else {
            body
        };
        // 讀數和提示照內容寬，一行放不下提示換到下一行（各自最多一行寬、截斷）：原本讀數 flex_1 只拿剩下的，
        // 畫面窄（右邊有範例說明）時提示把整行佔滿，讀數一個字都看不到
        let status = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_x(px(16.))
            .gap_y(px(2.))
            .pt(px(8.))
            .text_size(tx(12.))
            .text_color(rgb(t.muted))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(tx(13.))
                    .text_color(rgb(t.fg))
                    .children(info),
            )
            // 快捷鍵說明一行放不下就折成兩行，再長才截尾；外層靠右、裡面照左邊排
            // （text_right＋truncate 放不下時會把開頭的字裁掉）
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .justify_end()
                    .child(div().min_w_0().line_clamp(2).child(hint)),
            );
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(bar)
            .children(tabs)
            .children(match d {
                Doc::Wave(o) if !bare && self.chip.trig.open => Some(self.trig_bar(o, t, cx)),
                _ => None,
            })
            .children(match d {
                Doc::Wave(o) if !bare && self.chip.dec.open => Some(self.dec_bar(o, t, cx)),
                _ => None,
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    // 窄視窗題目在上、波形在下
                    .when(tight && drill.is_some(), |d| d.flex_col())
                    .children(drill.map(|x| {
                        crate::ui::apart("pick-chip-drill", self.jr_drill_view(x, tight, t, cx))
                    }))
                    .when(!tight && drill.is_some(), |d| {
                        d.child((div().flex_none().h_full().px(px(8.))).child(self.splitter(
                            &crate::split::CHIP_DRILL,
                            t,
                            cx,
                        )))
                    })
                    .children(left.map(|l| crate::ui::apart("pick-chip-left", l)))
                    .when(line, |d| {
                        d.child((div().flex_none().h_full().px(px(8.))).child(self.splitter(
                            &crate::split::CHIP_LEFT,
                            t,
                            cx,
                        )))
                    })
                    .when(!cover, |d| {
                        d.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .min_h_0()
                                .when(!tight || drill.is_none(), |d| d.h_full())
                                .flex()
                                .flex_col()
                                .children(board)
                                .child(
                                    div()
                                        .relative()
                                        .flex_1()
                                        .min_h_0()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            (div().absolute().size_full()).child(surface(
                                                self.chip.room.clone(),
                                                |_, _, _| {},
                                            )),
                                        )
                                        // 訊號不多時波形只佔它要的高度；多到擠掉下面的說明就自己捲
                                        .child(
                                            div()
                                                .min_h(
                                                    px(dw::AXIS_H as f32 + 2. * dw::ROW_H as f32),
                                                )
                                                .map(|d| match wave_h.filter(|_| !bare) {
                                                    Some(h) => d.h(px(h)),
                                                    None => d.flex_1(),
                                                })
                                                .flex()
                                                .flex_col()
                                                .child(body),
                                        )
                                        .children(below),
                                )
                                .child(status),
                        )
                    }),
            )
            .into_any_element()
    }

    /// 訊號不多時波形下面空著：寫這個範例看哪裡、名詞（同「說明」分頁那張卡）。空得不夠就不寫
    fn look_below(&self, o: &Opened, wave_h: f32, t: &Tokens) -> Option<AnyElement> {
        let x = self.ex_here(&o.path)?;
        if x.look_at.trim().is_empty() {
            return None;
        }
        // 波形至少留 [`LOOK_ROWS`] 列，剩下的先給說明
        let rows = (dw::AXIS_H + LOOK_ROWS * dw::ROW_H) as f32;
        let fits = unpx(self.chip.room.get().size.height) >= wave_h.min(rows) + LOOK_MIN_H;
        Some(
            div()
                .flex_1()
                .min_h(px(if fits { LOOK_MIN_H } else { 0. }))
                .when(fits, |d| {
                    d.child(
                        div()
                            .id("chip-look")
                            .size_full()
                            .overflow_y_scroll()
                            .pt(px(16.))
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .child(part(self.play_look(), &x.look_at, t).max_w(px(LOOK_W)))
                            .child((div().flex().flex_wrap().gap(px(16.))).children(
                                (x.concepts.iter()).map(|c| part(&c.term, &c.text, t).w(px(240.))),
                            )),
                    )
                })
                .into_any_element(),
        )
    }

    /// 「說明」分頁的操作說明：每個波形都一樣，所以放在分頁裡，不跟波形擠同一個畫面
    fn wave_help(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let card = explain(
            "chip-wave-help",
            "怎麼看波形",
            "回到波形",
            t,
            cx,
            |r| r.chip.about = false,
        )
        .w_full()
        .ml(px(0.));
        let item = |l: &str, s: &str| part(l, s, t).w(px(280.));
        card.child(para(
                "每一列是一條訊號，橫的是時間，越往右越晚；最上面是時間刻度。",
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(16.))
                    .child(item(
                        "一條線",
                        "只有 1 個位元的訊號：線在上面是 1、在下面是 0，跳上跳下的地方就是它改變的那一刻。",
                    ))
                    .child(item(
                        "一格一格",
                        "名字後面有 [8] 的是好幾個位元一起看（匯流排），每一格寫那段時間的值。預設 16 進位；上面的「16 進位」點一下換（10、有號 10、2 進位），在名字上按右鍵只換那一條。",
                    ))
                    .child(item(
                        "量時間",
                        "在波形上點一下放游標，下面一行寫那個時間；Shift＋點放第二條，會算兩條差多少。",
                    ))
                    .child(item(
                        "看別的訊號",
                        "左邊勾要看的訊號；模組那行的「全選」一次勾整組。點名字選起來，按住上下拖換順序。",
                    ))
                    .child(item(
                        "觸發",
                        "像邏輯分析儀那樣，等到某個條件才停。按上面的「觸發」，點一條訊號的名字，選它要等什麼（0、1、↑ 變 1 的那一刻、↓ 變 0 的那一刻，匯流排打一個值）；可以設好幾條，全部成立的那一刻游標才停。",
                    ))
                    .child(item(
                        "翻譯",
                        "晶片之間常用 UART、SPI、I2C 一個位元一個位元傳字。按上面的「翻譯」選哪一種，會照名字先猜哪條訊號是哪條線（不對就點訊號名字，再按那條線），翻出來的字畫在波形下面，有錯的是紅的。",
                    ))
                    .child(item(
                        "鍵盤",
                        "← → 跳到上／下一個變化（選起來那條，沒選就全部），↑ ↓ 換選的列，R 換進位，M 在游標加書籤，T 開觸發、N 找下一次（Shift＋N 上一次），S 存成這個設計的視圖（下次照這樣打開），G 跳到選的訊號在原始碼的宣告、D 跳到寫它的那行，F 看整段，＋ − 縮放。",
                    )),
            )
            .into_any_element()
    }

    /// 波形上面那排工具列：跳上／下一個變化、進位、書籤、收第二條游標（每個都有快捷鍵，寫在提示裡）
    fn chip_wave_buttons(&self, o: &Opened, cx: &mut Context<Self>) -> AnyElement {
        let who = if o.sel.is_some() {
            "選起來那條"
        } else {
            "勾的訊號"
        };
        let rx = o.sel.map_or_else(
            || o.picked.first().map_or(Radix::Hex, |&i| o.rx(i)),
            |s| o.rx(s),
        );
        let marked = o.cursor.is_some_and(|c| o.marks.binary_search(&c).is_ok());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .child(
                Button::new("chip-prev")
                    .ghost()
                    .small()
                    .icon(Lucide::ChevronLeft)
                    .tooltip(format!("游標跳到{who}上一個變化（←）"))
                    .on_click(cx.listener(|r, _, _, cx| r.chip_edge(false, cx))),
            )
            .child(
                Button::new("chip-next")
                    .ghost()
                    .small()
                    .icon(Lucide::ChevronRight)
                    .tooltip(format!("游標跳到{who}下一個變化（→）"))
                    .on_click(cx.listener(|r, _, _, cx| r.chip_edge(true, cx))),
            )
            .child(
                Button::new("chip-radix")
                    .ghost()
                    .small()
                    .label(rx.label())
                    .tooltip(format!("{who}的匯流排用幾進位寫，點一下換（R）"))
                    .on_click(cx.listener(|r, _, _, cx| r.chip_radix(cx))),
            )
            .child(
                Button::new("chip-mark")
                    .ghost()
                    .small()
                    .label(if marked { "拿掉書籤" } else { "書籤" })
                    .tooltip("在游標那裡加書籤，再按一次拿掉（M）")
                    .on_click(cx.listener(|r, _, _, cx| r.chip_mark(cx))),
            )
            .child(
                Button::new("chip-trig")
                    .ghost()
                    .small()
                    .label("觸發")
                    .selected(self.chip.trig.open)
                    .tooltip("等到某個條件才停：設好每條訊號要等什麼，游標跳到全部成立的那一刻（T）")
                    .on_click(cx.listener(|r, _, _, cx| r.trig_toggle(cx))),
            )
            .child(
                Button::new("chip-decode")
                    .ghost()
                    .small()
                    .label("翻譯")
                    .selected(self.chip.dec.open)
                    .tooltip("UART、SPI、I2C 的線翻成字，畫在波形下面")
                    .on_click(cx.listener(|r, _, _, cx| r.dec_toggle(cx))),
            )
            .children(self.board_button(o, cx))
            .children(self.sim_design_of_wave(&o.path).map(|d| {
                Button::new("chip-save-view")
                    .ghost()
                    .small()
                    .label("存視圖")
                    .loading(self.chip.sim.saving)
                    .disabled(self.chip.sim.saving)
                    .tooltip(format!("存成 {d} 的視圖：下次打開這個設計的波形，照現在勾的訊號、進位、時間和游標（S）"))
                    .on_click(cx.listener(|r, _, _, cx| r.sim_save_view(cx)))
            }))
            .children(self.sim_design_of_wave(&o.path).map(|_| {
                Button::new("chip-decl")
                    .ghost()
                    .small()
                    .label("宣告")
                    .disabled(o.sel.is_none())
                    .tooltip("選起來那條訊號在原始碼哪裡宣告（G）")
                    .on_click(cx.listener(|r, _, _, cx| r.sim_trace(false, cx)))
            }))
            .children(self.sim_design_of_wave(&o.path).map(|_| {
                Button::new("chip-drv")
                    .ghost()
                    .small()
                    .label("驅動")
                    .disabled(o.sel.is_none())
                    .tooltip("跳到寫這條訊號的那行（assign、always），再按換下一處（D）")
                    .on_click(cx.listener(|r, _, _, cx| r.sim_trace(true, cx)))
            }))
            .children(o.cursor2.map(|_| {
                Button::new("chip-c2")
                    .ghost()
                    .small()
                    .label("收第二條")
                    .tooltip("拿掉 Shift＋點放的第二條游標（Esc）")
                    .on_click(cx.listener(|r, _, _, cx| {
                        if let Some(o) = r.chip.wave_mut() {
                            o.cursor2 = None;
                            r.chip_changed(cx);
                        }
                    }))
            }))
            .into_any_element()
    }

    /// 波形：nook-draw 的 wave 畫的 Prim 畫到 gpui；滾輪、拖曳、點一下接在這塊上
    fn chip_wave(&self, o: &Opened, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        // 還沒算好的第一次：先用一個空的佔高度，量到寬度就會算
        let mut view = o.view.clone().unwrap_or_else(|| dw::WaveView {
            t0: o.win.0,
            t1: o.win.1,
            unit: String::new(),
            cursor: None,
            cursor2: None,
            sel: None,
            marks: Vec::new(),
            rows: Vec::new(),
        });
        // 選取、書籤不用重算段，畫的時候才放進去
        view.sel = o.sel_row();
        view.marks = (o.marks.iter().enumerate())
            .map(|(i, &m)| (m, format!("M{}", i + 1)))
            .collect();
        let colors = chip_theme::WAVE;
        // 訊號名和波形中間那條：疊在圖上，還沒量到寬就先不放
        let w = f64::from(o.view_w);
        let names = (w > 0.).then(|| {
            (div().absolute().top_0().bottom_0())
                .left(px(dw::label_w(w) as f32))
                .child(self.splitter_to(
                    &split::WAVE_NAMES,
                    dw::label_w(w) as f32,
                    dw::label_max(w) as f32,
                    t,
                    cx,
                ))
        });
        let wave = self.chip_surface(
            cx,
            surface(self.chip.area.clone(), move |b, window, cx| {
                let m = qt_chart_gpui::GpuiMeasurer::new(window, cx, zoom);
                let font = window.text_style().font();
                for p in view.prims(f64::from(unpx(b.size.width)), &colors, &m) {
                    qt_chart_gpui::paint_prim(&font, 1., zoom(), &p, b.origin, window, cx);
                }
            }),
        );
        (div().relative().flex_1().min_h_0().flex().flex_col())
            .child(wave)
            .children(names)
            .into_any_element()
    }

    /// 畫圖那塊的外框：滾輪、拖曳、點一下、滑鼠停留都接在這裡，照開的檔分過去
    fn chip_surface(&self, cx: &mut Context<Self>, inner: impl IntoElement) -> AnyElement {
        div()
            .id("chip-area")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            // 專業 EDA 軟體的畫布都是黑底（#719），不跟淺色主題
            .bg(rgb(chip_theme::COLORS.bg))
            .rounded(px(6.))
            .cursor_pointer()
            .on_scroll(cx.listener(|r, ev: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                r.chip_scroll(ev, cx);
            }))
            .on_mouse_down(gpui_kit::MouseButton::Left, crate::ui::own_drag)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|r, ev: &MouseDownEvent, _, _| {
                    let (x, y, aw, _) = local(&r.chip.area, ev.position);
                    let from = match r.chip.cur.as_ref() {
                        // 名字欄：按住拖上拖下換順序
                        Some(Doc::Wave(o)) if x < dw::label_w(aw) => match o.row_sig(y) {
                            Some(s) => Start::Row(s),
                            None => return,
                        },
                        Some(Doc::Wave(o)) => Start::Wave(o.win),
                        Some(Doc::Gds(g)) => match g.win {
                            Some(_) if ev.modifiers.shift => Start::Ruler((x, y)),
                            Some(w) => Start::Gds(w),
                            None => return,
                        },
                        Some(Doc::Sch(s)) => match s.cam {
                            Some(c) => Start::Sch(c),
                            None => return,
                        },
                        Some(Doc::Scope(s)) => Start::Scope(s.win),
                        Some(Doc::Src(_)) => return,
                        None => return,
                    };
                    r.chip.drag = Some(Drag {
                        at: ev.position,
                        moved: false,
                        from,
                    });
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|r, ev: &MouseDownEvent, _, cx| {
                    // 名字欄按右鍵：選那列、換它的進位（GTKWave／Surfer 是右鍵選 Data Format）
                    let (x, y, aw, _) = local(&r.chip.area, ev.position);
                    let Some(o) = r.chip.wave_mut() else { return };
                    let Some(s) = o.row_sig(y).filter(|_| x < dw::label_w(aw)) else {
                        return;
                    };
                    o.sel = Some(s);
                    r.chip_radix(cx);
                }),
            )
            .on_hover(cx.listener(|r, over: &bool, _, cx| {
                if !over {
                    r.chip_unhover(cx);
                }
            }))
            .on_mouse_move(cx.listener(|r, ev: &MouseMoveEvent, _, cx| {
                if ev.pressed_button != Some(MouseButton::Left) {
                    r.chip.drag = None;
                    if let Some(Doc::Sch(_)) = r.chip.cur {
                        r.chip_hover(ev.position, cx);
                    }
                    return;
                }
                r.chip_drag(ev.position, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|r, ev: &MouseUpEvent, _, cx| {
                    let Some(d) = r.chip.drag.take() else { return };
                    let (x, _, w, _) = local(&r.chip.area, ev.position);
                    if let (false, Some(Doc::Sch(_))) = (d.moved, r.chip.cur.as_ref()) {
                        r.chip_pick_net(ev.position, cx);
                        return;
                    }
                    if let (false, Some(Doc::Scope(_))) = (d.moved, r.chip.cur.as_ref()) {
                        return r.chip_scope_click(ev.position, ev.modifiers.shift, cx);
                    }
                    let Some(o) = r.chip.wave_mut() else { return };
                    if let Start::Row(s) = d.from {
                        // 點名字：選它；再點一次取消
                        if !d.moved {
                            o.sel = if o.sel == Some(s) { None } else { Some(s) };
                            r.chip_changed(cx);
                        }
                        return;
                    }
                    if d.moved {
                        return;
                    }
                    if let Some(at) = o.view.as_ref().and_then(|v| v.time_at(w, x)) {
                        if ev.modifiers.shift {
                            o.cursor2 = Some(at);
                        } else {
                            o.cursor = Some(at);
                        }
                        r.chip_changed(cx);
                    }
                }),
            )
            .child(inner)
            .into_any_element()
    }

    /// 滾輪：以滑鼠那裡為中心縮放（往上捲放大，捲 100 像素一倍）；波形按 Shift 是上下捲列
    fn chip_scroll(&mut self, ev: &ScrollEvent, cx: &mut Context<Self>) {
        let d = ev.delta.pixel_delta(px(20.));
        let (dx, dy) = (unpx(d.x), unpx(d.y));
        let (x, y, w, h) = local(&self.chip.area, ev.position);
        let c = &mut self.chip;
        let up = 2f64.powf(f64::from(dy) / 100.);
        match c.cur.as_mut() {
            Some(Doc::Wave(o)) => {
                // Shift＋滾輪上下捲列（Mac 按 Shift 會變成橫向的量）
                if ev.modifiers.shift {
                    c.acc += if dy != 0. { dy } else { dx };
                    let n = (c.acc / dw::ROW_H as f32).trunc();
                    c.acc -= n * dw::ROW_H as f32;
                    if n == 0. {
                        return;
                    }
                    o.top = o.top.saturating_add_signed(-(n as isize));
                } else {
                    if dy == 0. {
                        return;
                    }
                    // 名字欄上捲：以畫面中間為準
                    let at = (o.view.as_ref())
                        .and_then(|v| v.time_at(w, x))
                        .unwrap_or(o.win.0 + (o.win.1 - o.win.0) / 2);
                    o.win = cw::zoom(o.win, at, 1. / up, o.range);
                }
            }
            Some(Doc::Gds(g)) if dy != 0. => {
                let Some(win) = g.win else { return };
                g.win = Some(win.zoom_at(w as u32, h as u32, x, y, up));
            }
            Some(Doc::Sch(s)) if dy != 0. => {
                let Some(cam) = s.cam.as_mut() else { return };
                s.doc.zoom(cam, up, (x, y), (w, h));
            }
            Some(Doc::Scope(s)) if dy != 0. => s.zoom(up, Some((w, x))),
            _ => return,
        }
        self.chip_changed(cx);
    }

    /// 按著左鍵拖：從按下去那時的畫面加上拖的距離
    fn chip_drag(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let (x, y, w, h) = local(&self.chip.area, at);
        let c = &mut self.chip;
        let (Some(d), Some(doc)) = (c.drag.as_mut(), c.cur.as_mut()) else {
            return;
        };
        let (dx, dy) = (unpx(at.x - d.at.x), unpx(at.y - d.at.y));
        d.moved |= dx.hypot(dy) > DRAG_PX;
        if !d.moved {
            return;
        }
        let (dx, dy) = (f64::from(dx), f64::from(dy));
        match (doc, &d.from) {
            (Doc::Wave(o), Start::Row(s)) => {
                // 拖到哪一列就插到那裡（拖出上下就停在最前、最後看得到的那列）
                let rows = o.view.as_ref().map_or(0, |v| v.rows.len());
                let r = ((y - dw::AXIS_H) / dw::ROW_H)
                    .floor()
                    .clamp(0., rows.saturating_sub(1) as f64);
                let to = (o.top + r as usize).min(o.picked.len().saturating_sub(1));
                let Some(from) = o.picked.iter().position(|p| p == s) else {
                    return;
                };
                if from == to {
                    return;
                }
                let s = o.picked.remove(from);
                o.picked.insert(to, s);
                o.sel = Some(s);
                self.chip.own = true;
            }
            (Doc::Wave(o), Start::Wave(win)) => {
                o.win = cw::pan(
                    *win,
                    dx,
                    f64::from(o.view_w) - dw::label_w(f64::from(o.view_w)),
                    o.range,
                )
            }
            (Doc::Gds(g), Start::Ruler(a)) => {
                let Some(win) = g.win else { return };
                g.ruler = Some((win, *a, (x, y)));
            }
            (Doc::Gds(g), Start::Gds(win)) => g.win = Some(win.pan(w as u32, h as u32, dx, dy)),
            (Doc::Sch(s), Start::Sch(cam)) => {
                let mut cam = *cam;
                cam.pan(dx, dy);
                s.cam = Some(cam);
            }
            (Doc::Scope(s), Start::Scope(win)) => s.drag(*win, dx, w),
            _ => return,
        }
        self.chip_changed(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swap::tests::{offline, root, what};

    const VCD: &str = "$timescale 1ns $end
$scope module top $end
$var wire 1 ! clk $end
$var wire 8 \" data [7:0] $end
$upscope $end
$enddefinitions $end
#0
0!
b00000000 \"
#10
1!
b00001111 \"
#20
0!
";

    /// 波形自己排過、設了觸發或翻譯：切到別頁也不自己重開；換檔就不算，沒存成也還算
    #[gpui_kit::test]
    fn own_wave_view_keeps_it_open(cx: &mut gpui_kit::TestAppContext) {
        let (r, cx) = root(cx);
        offline(&r, cx);
        let dir = std::env::temp_dir().join(format!("nook-own-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.vcd");
        std::fs::write(&file, VCD).unwrap();
        let open = |cx: &mut gpui_kit::VisualTestContext| {
            r.update(cx, |r, cx| r.chip_open(file.clone(), cx));
            cx.run_until_parked();
            assert_eq!(what(&r, cx), None, "剛開");
        };
        let kept = Some("晶片頁有還沒存的");
        type Do = fn(&mut Root, &mut Context<Root>);
        let acts: [Do; 7] = [
            |r, cx| {
                let id = r.chip.wave_mut().unwrap().tree[0].signals[0].id;
                r.chip_toggle(id, cx)
            },
            |r, cx| r.chip_toggle_module(0, cx),
            |r, cx| {
                let o = r.chip.wave_mut().unwrap();
                o.sel = o.picked.first().copied();
                r.chip_sel_step(true, true, cx)
            },
            |r, cx| {
                let o = r.chip.wave_mut().unwrap();
                o.sel = o.picked.first().copied();
                r.chip_radix(cx)
            },
            |r, cx| {
                r.chip.wave_mut().unwrap().cursor = Some(10);
                r.chip_mark(cx)
            },
            |r, _| {
                let o = r.chip.wave_mut().unwrap();
                let sig = o.picked[0];
                o.trigs.push(cw::Trig {
                    sig,
                    radix: Radix::Hex,
                    cond: cw::Cond::Rise,
                })
            },
            |r, _| r.chip.wave_mut().unwrap().dec.proto = Some(0),
        ];
        for (i, act) in acts.into_iter().enumerate() {
            open(cx);
            r.update(cx, act);
            assert_eq!(what(&r, cx), kept, "{i}");
        }
        open(cx);
        r.update(cx, |r, cx| {
            r.chip.sim.waves.insert("a".into(), file.clone());
            r.chip.own = true;
            r.sim_save_view(cx);
            assert!(!r.chip.own, "送出去了");
        });
        cx.run_until_parked();
        assert_eq!(what(&r, cx), kept, "沒存成");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 撥過的開關、旋鈕，擺過的元件，在等的模擬、比對：切到別頁也不自己重開
    #[gpui_kit::test]
    fn own_chip_work_keeps_it_open(cx: &mut gpui_kit::TestAppContext) {
        let (r, cx) = root(cx);
        let kept = Some("晶片頁有還沒存的");
        let mut chip = |f: &dyn Fn(&mut Chip), want, why: &str| {
            r.update(cx, |r, _| f(&mut r.chip));
            assert_eq!(what(&r, cx), want, "{why}");
        };
        chip(
            &|c| {
                let spec = serde_json::json!({"design": "counter", "step": 2, "inputs": [
                    {"sig": "Top.en", "name": "允許 en", "width": 1, "init": 0}]});
                let spec = serde_json::from_value(spec).unwrap();
                c.board.play.now = Some(nook_core::play::Play::new("counter", spec));
            },
            None,
            "還沒撥",
        );
        chip(
            &|c| c.board.play.now.as_mut().unwrap().flip(0, 0, 7),
            kept,
            "撥過開關",
        );
        chip(&|c| c.board.play.now = None, None, "關掉");
        chip(
            &|c| {
                let run = |i: usize| {
                    serde_json::json!({"at": [i], "t": [0, 1], "signals": [
                    {"name": "Y", "input": false, "v": [1.8, 0]}],
                    "measure": {"delay_fall_ps": 20}, "marks": []})
                };
                let v = serde_json::json!({"cell": "inv", "vdd": 1.8, "corner": "tt", "temp_c": 27,
                    "knobs": [{"key": "load_ff", "name": "負載", "unit": "fF", "values": [1, 5], "start": 0}],
                    "runs": [run(0), run(1)]});
                let s = nook_core::sweep::Sweep::new(serde_json::from_value(v).unwrap());
                c.sweep.now = Some(("inv".into(), s.unwrap()));
            },
            None,
            "還沒撥",
        );
        chip(
            &|c| assert!(c.sweep.now.as_mut().unwrap().1.set(0, 1)),
            kept,
            "撥過旋鈕",
        );
        chip(&|c| c.sweep.now.as_mut().unwrap().1.reset(), None, "撥回去");
        chip(
            &|c| c.jr.place = Some(nook_draw::play::Placing::lesson()),
            kept,
            "擺過元件",
        );
        chip(&|c| c.jr.place = None, None, "收掉");
        chip(
            &|c| {
                let spec = serde_json::json!({"design": "m", "module": "m", "ports": [
                    {"name": "y", "dir": "out", "width": 1}], "stub": "module m(output y);\nendmodule\n"});
                let spec = serde_json::from_value(spec).unwrap();
                let mut w = nook_core::write::Write::new("m", spec, None);
                assert!(w.send());
                c.write.now = Some(w);
            },
            kept,
            "在比對",
        );
        chip(&|c| c.write.now = None, None, "比完");
        chip(&|c| c.sim.wait(true), kept, "在等模擬");
        chip(&|c| c.sim.wait(false), None, "回來了");
    }
}
