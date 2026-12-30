//! 手寫板（#1300，Nook、QuarkTech、Herdr 共用）：他寫的筆劃、橡皮擦、退一筆，她圈的和寫回來的字，匯出給模型看的圖。
//! 電腦手機同一份。畫面座標由呼叫端給像素加板寬 `w`，裡面一律存板寬比例（y 可以大於 1，板往下長）。
//! 輸出 qt-chart 的 Prim（CSS 像素、pr=1，不含底色）。不連網、不寫檔、不寫 log；`Debug` 只印數量。
use std::f64::consts::TAU;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use qt_chart::render::text::make_font;
use qt_chart::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};
use serde_json::{json, Value};

pub mod carry;
pub mod link;
pub mod tex;
use tex::{outline, Drawn, Seg, Shape};

const MAX_STROKES: usize = 2000;
const MAX_POINTS: usize = 4000;
/// 整塊板最多幾個點、草稿字串最多幾 byte、id 最長幾個 byte
const MAX_TOTAL: usize = 200_000;
const MAX_SAVED: usize = 16 << 20;
const MAX_ID: usize = 64;
const MAX_UNDO: usize = 200;
const MAX_MARKS: usize = 8;
/// 她寫的式子一次最多排多久（超過的照原文寫）
const TEX_TIME: Duration = Duration::from_secs(2);
/// 她寫的字高（畫面像素）最小多少、最大是板寬的幾分之一
const MIN_EM: f64 = 14.0;
const MAX_EM: f64 = 0.125;
const MAX_LINES: usize = 20;
/// y 最多到板寬的幾倍
const MAX_Y: f64 = 100.0;
/// 橡皮擦的半徑（畫面像素）
const ERASER: f64 = 12.0;
/// 筆寬隨速度：每毫秒走板寬的幾分之幾算慢、算快
const SLOW: f64 = 0.0002;
const FAST: f64 = 0.002;
/// 慢、快、點一下時是基本寬的幾倍
const THICK: f64 = 1.5;
const THIN: f64 = 0.6;
const TAP: f64 = 1.25;
/// 寬度走幾倍基本寬追上；差超過基本寬的幾倍就換一段
const EASE: f64 = 6.0;
const STEP: f64 = 0.08;
/// 轉超過 45 度算急轉
const CORNER: f64 = 0.707;
/// 板子最下面留多少可以接著寫（畫面像素）
const ROOM: f64 = 160.0;

/// 捲過去時離板子的邊多遠
const EDGE: f64 = 12.0;
/// 匯出的圖：長邊上限、板寬最多放大到幾像素、四周留白（板寬比例）
const LONG_SIDE: f64 = 1568.0;
const BOARD_PX: f64 = 1200.0;
const MARGIN: f64 = 0.02;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Pen,
    Eraser,
}

/// 兩個人的顏色（0xRRGGBB）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ink {
    pub me: u32,
    pub her: u32,
}

/// 板子上的一塊（板寬比例）
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Area {
    fn point(x: f64, y: f64) -> Self {
        Self {
            x,
            y,
            w: 0.0,
            h: 0.0,
        }
    }

    /// 平的減號、直的 1、只點一下：框至少跟筆一樣粗，後端不收 0
    fn thick(self) -> Self {
        let (w, h) = (self.w.max(PEN), self.h.max(PEN));
        Self {
            x: (self.x - (w - self.w) / 2.0).clamp(0.0, 1.0 - w),
            y: (self.y - (h - self.h) / 2.0).max(0.0),
            w,
            h,
        }
    }

    fn join(self, o: Self) -> Self {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        Self {
            x,
            y,
            w: (self.x + self.w).max(o.x + o.w) - x,
            h: (self.y + self.h).max(o.y + o.h) - y,
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct Export {
    /// 白底；他的黑、她的藍
    pub png: Vec<u8>,
    /// 這張圖是板子的哪一塊
    pub crop: Area,
    /// 他寫的每一行（由上到下）
    pub lines: Vec<Area>,
    /// 匯出那一刻的 [`Pad::revision`]：跟上次送的一樣就不用重送
    pub revision: u64,
}

/// 圖裡就是他寫的字：只印大小和數量
impl fmt::Debug for Export {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Export({} bytes, {} lines, revision {})",
            self.png.len(),
            self.lines.len(),
            self.revision as u32
        )
    }
}

#[derive(Clone)]
struct Stroke {
    id: String,
    /// (x, y, 毫秒)
    pts: Vec<(f64, f64, u64)>,
}

/// 原筆號和復原輪次。同步格式最多 64 字，過長的原筆號用固定長度的摘要。
fn stroke_version(id: &str) -> (std::borrow::Cow<'_, str>, u64) {
    if let Some((n, root)) = id.strip_prefix('r').and_then(|s| s.split_once('_')) {
        if n.len() == 16 && !root.is_empty() {
            if let Ok(n) = u64::from_str_radix(n, 16) {
                return (root.into(), n);
            }
        }
    }
    if id.len() > MAX_ID - 18 {
        let hash = <sha2::Sha256 as sha2::Digest>::digest(id.as_bytes());
        return (format!("{hash:x}")[..40].to_owned().into(), 0);
    }
    (id.into(), 0)
}

impl Stroke {
    fn area(&self) -> Option<Area> {
        self.pts
            .iter()
            .map(|p| Area::point(p.0, p.1))
            .reduce(Area::join)
    }

    /// 離 (x, y) 在 r 以內
    fn near(&self, x: f64, y: f64, r: f64) -> bool {
        let dist = |a: (f64, f64, u64), b: (f64, f64, u64)| {
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let len = dx * dx + dy * dy;
            let t = if len > 0.0 {
                (((x - a.0) * dx + (y - a.1) * dy) / len).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (x - a.0 - t * dx).hypot(y - a.1 - t * dy)
        };
        match self.pts.as_slice() {
            [p] => dist(*p, *p) <= r,
            pts => pts.windows(2).any(|s| dist(s[0], s[1]) <= r),
        }
    }
}

/// 左上角和字高（板寬比例）、原文
#[derive(Clone)]
struct Words {
    x: f64,
    y: f64,
    s: f64,
    said: String,
}

impl Words {
    /// 在寬 `w` 的板子上一個字多大
    fn em(&self, w: f64) -> f64 {
        (self.s * w).clamp(MIN_EM, (w * MAX_EM).max(MIN_EM))
    }
}

#[derive(Clone)]
enum Mark {
    Circle(Area),
    /// 排好的線條（排不出來是 None，照原文寫）
    Tex(Words, Option<Drawn>),
    Text(Words),
}

#[derive(Clone)]
enum Op {
    Add(String),
    /// 照拿掉的順序記（原本的位置、筆劃）
    Remove(Vec<(usize, Stroke)>),
}

/// 手指或筆按著的時候
#[derive(Clone)]
enum Held {
    /// 合併另一台的整板時，正在寫的這筆跟著往下移了多少
    Pen(f64),
    /// 上一個位置、這一下擦掉的
    Eraser(f64, f64, Vec<(usize, Stroke)>),
}

#[derive(Clone)]
pub struct Pad {
    id: String,
    who: String,
    next: u64,
    strokes: Vec<Stroke>,
    marks: Vec<Mark>,
    undo: Vec<Op>,
    held: Option<Held>,
    revision: u64,
    /// 他按過幾次「全部清掉」（[`link`] 照這個叫另一台也清）
    clears: u64,
    /// 曾與別台同步，刪除後不能再用同一筆號。
    linked: bool,
    /// 每筆已刪到的輪次。斷線、換連線後復原也要超過這一輪。
    deleted: std::collections::HashMap<String, u64>,
}

impl fmt::Debug for Pad {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Pad({} strokes, {} marks, revision {})",
            self.strokes.len(),
            self.marks.len(),
            self.revision as u32
        )
    }
}

/// 開了幾塊板。版數的高位是它：每塊板（讀回來的也算新的一塊）的版數都不會跟別塊的一樣，
/// 上傳過的圖才不會被當成別塊板的
static BOARDS: AtomicU64 = AtomicU64::new(1);
const REVISIONS: u32 = 32;

/// 兩個版數是不是同一塊板的
fn same_board(a: u64, b: u64) -> bool {
    a >> REVISIONS == b >> REVISIONS
}

impl Pad {
    /// `who`：這台的短代號，筆劃 id 是「代號-序號」。要跟別台同步（[`link`]）的，
    /// 每塊板都要不一樣，App 重開也要換：一樣的話兩台不同的字會被當成同一筆，合不起來
    pub fn new(id: &str, who: &str) -> Self {
        Self {
            id: id.into(),
            who: who.into(),
            next: 1,
            strokes: Vec::new(),
            marks: Vec::new(),
            undo: Vec::new(),
            held: None,
            revision: BOARDS.fetch_add(1, Ordering::Relaxed) << REVISIONS,
            clears: 0,
            linked: false,
            deleted: Default::default(),
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// 每改一次就不一樣；別塊板、讀回來的板也不會撞到
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// 他自己沒寫任何東西
    pub fn is_empty(&self) -> bool {
        self.strokes.is_empty()
    }

    pub fn down(&mut self, x: f64, y: f64, t_ms: u64, w: f64, tool: Tool) {
        self.up();
        let Some((x, y)) = ratio(x, y, w) else { return };
        match tool {
            Tool::Pen => {
                if self.strokes.len() >= MAX_STROKES || self.points() >= MAX_TOTAL {
                    return;
                }
                let id = format!("{}-{}", self.who, self.next);
                self.next += 1;
                self.strokes.push(Stroke {
                    id,
                    pts: vec![(x, y, t_ms)],
                });
                self.held = Some(Held::Pen(0.0));
                self.revision += 1;
            }
            Tool::Eraser => {
                let mut gone = Vec::new();
                self.erase(x, y, w, &mut gone);
                self.held = Some(Held::Eraser(x, y, gone));
            }
        }
    }

    /// true＝畫面要重畫
    pub fn drag(&mut self, x: f64, y: f64, t_ms: u64, w: f64) -> bool {
        let Some((x, y)) = ratio(x, y, w) else {
            return false;
        };
        let before = self.revision;
        let room = self.points() < MAX_TOTAL;
        match self.held.take() {
            Some(Held::Pen(offset)) => {
                let y = (y + offset).min(MAX_Y);
                if let Some(s) = self.strokes.last_mut() {
                    // 不到 1 像素的抖動不記
                    let far = s
                        .pts
                        .last()
                        .is_none_or(|p| (x - p.0).hypot(y - p.1) * w >= 1.0);
                    if far && room && s.pts.len() < MAX_POINTS {
                        s.pts.push((x, y, t_ms));
                        self.revision += 1;
                    }
                }
                self.held = Some(Held::Pen(offset));
            }
            Some(Held::Eraser(px, py, mut gone)) => {
                // 劃得快時兩個點隔很遠，中間也要擦
                let r = ERASER / w;
                let n = ((x - px).hypot(y - py) / (r / 2.0))
                    .ceil()
                    .clamp(1.0, 400.0);
                for i in 1..=n as usize {
                    let k = i as f64 / n;
                    self.erase(px + (x - px) * k, py + (y - py) * k, w, &mut gone);
                }
                self.held = Some(Held::Eraser(x, y, gone));
            }
            None => {}
        }
        self.revision != before
    }

    pub fn up(&mut self) {
        match self.held.take() {
            Some(Held::Pen(_)) => {
                if let Some(s) = self.strokes.last() {
                    let id = s.id.clone();
                    self.push(Op::Add(id));
                    // 提筆也算有變：寫到一半匯出的那張不含這筆
                    self.revision += 1;
                }
            }
            Some(Held::Eraser(_, _, gone)) if !gone.is_empty() => self.push(Op::Remove(gone)),
            _ => {}
        }
    }

    /// 第二指放下改成捲動：丟掉寫到一半的那筆（擦掉的照樣算）
    pub fn cancel(&mut self) {
        if matches!(self.held, Some(Held::Pen(_))) {
            self.held = None;
            self.strokes.pop();
            self.revision += 1;
        } else {
            self.up();
        }
    }

    /// [`Pad::undo`] 現在退不退得了（按鈕要不要變灰）
    pub fn can_undo(&self) -> bool {
        match &self.held {
            Some(Held::Pen(_)) => true,
            Some(Held::Eraser(_, _, gone)) if !gone.is_empty() => true,
            _ => !self.undo.is_empty(),
        }
    }

    pub fn undo(&mut self) -> bool {
        self.up();
        match self.undo.pop() {
            Some(Op::Add(id)) => self.strokes.retain(|s| s.id != id),
            Some(Op::Remove(gone)) => {
                // 斷線時別台可能已經復原一部分，或寫滿剩下的空間。放不下整次操作就原樣留下。
                let mut present: std::collections::HashMap<_, _> = self
                    .strokes
                    .iter()
                    .map(|s| (stroke_version(&s.id).0, s.pts.len()))
                    .collect();
                let mut points = self.points();
                let mut restore = Vec::with_capacity(gone.len());
                for (_, s) in &gone {
                    let known = present.entry(stroke_version(&s.id).0);
                    restore.push(matches!(
                        known,
                        std::collections::hash_map::Entry::Vacant(_)
                    ));
                    let len = known.or_default();
                    points += s.pts.len().saturating_sub(*len);
                    *len = (*len).max(s.pts.len());
                }
                if present.len() > MAX_STROKES || points > MAX_TOTAL {
                    self.undo.push(Op::Remove(gone));
                    return false;
                }
                for ((at, mut s), add) in gone.into_iter().zip(restore).rev() {
                    if !add {
                        let root = stroke_version(&s.id).0;
                        if let Some(current) = self
                            .strokes
                            .iter_mut()
                            .find(|v| stroke_version(&v.id).0 == root)
                        {
                            // 對端先復原了短筆，這次復原也要把本機保留的筆尾接回去。
                            if s.pts.len() > current.pts.len() {
                                current.pts = s.pts;
                            }
                            let id = current.id.clone();
                            self.rename_undo(&s.id, &id);
                        }
                        continue;
                    }
                    if self.linked {
                        let (root, n) = stroke_version(&s.id);
                        let n = n.max(self.deleted.get(root.as_ref()).copied().unwrap_or(0));
                        let next = format!("r{:016x}_{root}", n.saturating_add(1));
                        self.rename_undo(&s.id, &next);
                        s.id = next;
                    }
                    self.strokes.insert(at.min(self.strokes.len()), s);
                }
            }
            None => return false,
        }
        self.revision += 1;
        true
    }

    fn rename_undo(&mut self, old: &str, new: &str) {
        for op in &mut self.undo {
            if let Op::Add(id) = op {
                if id == old {
                    *id = new.to_owned();
                }
            }
        }
    }

    /// 全部清掉。他的筆劃退得回來，她的記號不行
    pub fn clear(&mut self) {
        self.up();
        if self.strokes.is_empty() && self.marks.is_empty() {
            return;
        }
        let mut gone = Vec::new();
        while let Some(s) = self.strokes.pop() {
            gone.push((self.strokes.len(), s));
        }
        if !gone.is_empty() {
            self.push(Op::Remove(gone));
        }
        self.marks.clear();
        self.clears += 1;
        self.revision += 1;
    }

    fn points(&self) -> usize {
        self.strokes.iter().map(|s| s.pts.len()).sum()
    }

    /// 提筆寫完的（正在寫的那一筆不算）
    fn written(&self) -> &[Stroke] {
        let held = usize::from(matches!(self.held, Some(Held::Pen(_))));
        &self.strokes[..self.strokes.len().saturating_sub(held)]
    }

    fn push(&mut self, op: Op) {
        self.undo.push(op);
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
    }

    /// (x, y) 是板寬比例
    fn erase(&mut self, x: f64, y: f64, w: f64, gone: &mut Vec<(usize, Stroke)>) {
        let r = ERASER / w;
        let mut i = 0;
        while i < self.strokes.len() {
            if self.strokes[i].near(x, y, r) {
                gone.push((i, self.strokes.remove(i)));
                self.revision += 1;
            } else {
                i += 1;
            }
        }
        let (px, py, r) = (x * w, y * w, ERASER);
        let before = self.marks.len();
        self.marks.retain(|m| {
            // 照畫出來的位置擦
            let a = place(m, w);
            let inside =
                px >= a.x - r && px <= a.x + a.w + r && py >= a.y - r && py <= a.y + a.h + r;
            // 圈只有邊擦得到，圈裡面的字照樣擦得到自己的
            let hollow = matches!(m, Mark::Circle(_))
                && px > a.x + r
                && px < a.x + a.w - r
                && py > a.y + r
                && py < a.y + a.h - r;
            !inside || hollow
        });
        if self.marks.len() != before {
            self.revision += 1;
        }
    }

    /// 回話的 `board.marks`。回收下幾個；換掉原本的
    pub fn set_marks(&mut self, marks: &Value) -> usize {
        self.set_marks_within(marks, TEX_TIME)
    }

    fn set_marks_within(&mut self, marks: &Value, time: Duration) -> usize {
        let started = Instant::now();
        self.marks = marks
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| mark(v, started.elapsed() < time))
            .take(MAX_MARKS)
            .collect();
        self.revision += 1;
        self.marks.len()
    }

    pub fn clear_marks(&mut self) {
        if !self.marks.is_empty() {
            self.marks.clear();
            self.revision += 1;
        }
    }

    /// 存草稿
    pub fn save(&self) -> String {
        let strokes: Vec<Value> = self
            .strokes
            .iter()
            .map(|s| {
                let pts: Vec<Value> = s.pts.iter().map(|p| json!([p.0, p.1, p.2])).collect();
                json!({"id": s.id, "by": "me", "pts": pts})
            })
            .collect();
        let marks: Vec<Value> = self
            .marks
            .iter()
            .map(|m| match m {
                Mark::Circle(a) => {
                    json!({"kind": "circle", "x": a.x, "y": a.y, "w": a.w, "h": a.h})
                }
                Mark::Tex(t, _) => {
                    json!({"kind": "tex", "x": t.x, "y": t.y, "s": t.s, "tex": t.said})
                }
                Mark::Text(t) => {
                    json!({"kind": "text", "x": t.x, "y": t.y, "s": t.s, "text": t.said})
                }
            })
            .collect();
        json!({"id": self.id, "strokes": strokes, "marks": marks}).to_string()
    }

    /// 草稿讀回；格式不對回 None。序號接在自己寫過的後面
    pub fn load(saved: &str, who: &str) -> Option<Self> {
        if saved.len() > MAX_SAVED {
            return None;
        }
        let v: Value = serde_json::from_str(saved).ok()?;
        let short = |s: &&str| !s.is_empty() && s.len() <= MAX_ID;
        let mut pad = Self::new(v["id"].as_str().filter(short)?, who);
        let list = v["strokes"].as_array()?;
        if list.len() > MAX_STROKES {
            return None;
        }
        let mut total = 0;
        for s in list {
            let id = s["id"].as_str().filter(short)?;
            let raw = s["pts"].as_array()?;
            if raw.is_empty() || raw.len() > MAX_POINTS {
                return None;
            }
            total += raw.len();
            if total > MAX_TOTAL {
                return None;
            }
            let pts = raw
                .iter()
                .map(|p| {
                    let x = p[0].as_f64().filter(|x| (0.0..=1.0).contains(x))?;
                    let y = p[1].as_f64().filter(|y| (0.0..=MAX_Y).contains(y))?;
                    Some((x, y, p[2].as_u64()?))
                })
                .collect::<Option<Vec<_>>>()?;
            if let Some(n) = id.strip_prefix(who).and_then(|r| r.strip_prefix('-')) {
                // 大到會撞號的是壞草稿
                let n: u64 = n.parse().ok().filter(|&n| n <= u64::from(u32::MAX))?;
                pad.next = pad.next.max(n + 1);
            }
            pad.strokes.push(Stroke { id: id.into(), pts });
        }
        pad.set_marks(&v["marks"]);
        Some(pad)
    }

    /// 內容高度加接著寫的空間；呼叫端取它和面板高的大者
    pub fn height(&self, w: f64) -> f64 {
        let mine = self.strokes.iter().filter_map(Stroke::area);
        let bottom = mine.map(|a| (a.y + a.h) * w).fold(0.0, f64::max);
        let hers = self.marks.iter().map(|m| place(m, w));
        let hers = hers.map(|a| a.y + a.h).fold(0.0, f64::max);
        bottom.max(hers) + ROOM
    }

    fn hers(&self, w: f64) -> Option<Area> {
        (self.marks.iter().map(|m| place(m, w))).reduce(|a, b| a.join(b))
    }

    /// 要多高才放得下她剛寫的那些；沒寫是 0
    pub fn hers_tall(&self, w: f64) -> f64 {
        self.hers(w).map_or(0.0, |a| a.h + 2.0 * EDGE)
    }

    /// 捲到哪才看得到剛寫的（`top`、`view` 是現在捲到哪、看得到多高）：
    /// `hers` 是她剛寫的那些，不然是他最後寫的那一行。本來就看得到就不動；太高放不下，
    /// 她的先看寫的字（圈只是指著他寫的），還是放不下就先看上面
    pub fn reveal(&self, w: f64, top: f64, view: f64, hers: bool) -> f64 {
        let area = if hers {
            let words = self.marks.iter().filter(|m| !matches!(m, Mark::Circle(_)));
            let words = words.map(|m| place(m, w)).reduce(|a, b| a.join(b));
            let fits = self.hers_tall(w) <= view;
            words.filter(|_| !fits).or_else(|| self.hers(w))
        } else {
            let last = self.strokes.last().and_then(Stroke::area);
            let line = last.map(|l| {
                let mid = l.y + l.h / 2.0;
                let same = |a: &Area| a.y <= mid && mid <= a.y + a.h;
                self.lines().into_iter().find(same).unwrap_or(l)
            });
            line.map(|a| Area {
                y: a.y * w,
                h: a.h * w,
                ..a
            })
        };
        let Some(a) = area else { return top };
        let (from, to) = (a.y - EDGE, a.y + a.h + EDGE);
        top.max(to - view).min(from).max(0.0)
    }

    pub fn prims(&self, w: f64, ink: &Ink) -> Vec<Prim> {
        let mut out = self.still_prims(w, ink);
        // 正在寫的在最上面
        out.extend(self.live_prims(w, ink));
        out
    }

    /// 寫好的和她寫的，不含正在寫的那一筆：手機先畫成一張，移動時只重畫 [`Pad::live_prims`]
    pub fn still_prims(&self, w: f64, ink: &Ink) -> Vec<Prim> {
        if !(w.is_finite() && w > 0.0) {
            return Vec::new();
        }
        let mut out = self.pen(self.written(), w, ink);
        out.extend(self.mark_prims(w, ink.her));
        out
    }

    /// 正在寫的那一筆；沒在寫是空的
    pub fn live_prims(&self, w: f64, ink: &Ink) -> Vec<Prim> {
        if !(w.is_finite() && w > 0.0) {
            return Vec::new();
        }
        self.pen(&self.strokes[self.written().len()..], w, ink)
    }

    fn pen(&self, strokes: &[Stroke], w: f64, ink: &Ink) -> Vec<Prim> {
        let width = (w * 0.005).clamp(2.0, 4.0);
        let me = css(ink.me);
        strokes
            .iter()
            .flat_map(|s| ribbon(&s.pts, w, width, &me))
            .collect()
    }

    fn mark_prims(&self, w: f64, color: u32) -> Vec<Prim> {
        let color = css(color);
        let width = (w * 0.005).clamp(2.0, 4.0);
        let mut out = Vec::new();
        for m in &self.marks {
            let a = place(m, w);
            match m {
                Mark::Circle(_) => {
                    let (cx, cy) = (a.x + a.w / 2.0, a.y + a.h / 2.0);
                    let path = (0..=48)
                        .map(|i| {
                            let t = f64::from(i) / 48.0 * TAU;
                            // 比橢圓方一點（四次方），框住的字四個角不被線壓到
                            let r = |v: f64| v.signum() * v.abs().sqrt();
                            let (x, y) = (cx + a.w / 2.0 * r(t.cos()), cy + a.h / 2.0 * r(t.sin()));
                            if i == 0 {
                                PathOp::MoveTo(x, y)
                            } else {
                                PathOp::LineTo(x, y)
                            }
                        })
                        .collect();
                    out.push(stroke(path, color.clone(), width));
                }
                Mark::Tex(_, Some(d)) => {
                    let em = a.w / d.width;
                    draw_tex(&mut out, d, a.x, a.y + d.up * em, em, &color);
                }
                Mark::Tex(t, None) | Mark::Text(t) => {
                    let em = t.em(w);
                    for (i, row) in wrap(&t.said, t.x * w, w, em).1.into_iter().enumerate() {
                        out.push(Prim::Text {
                            text: row,
                            x: a.x,
                            y: a.y + em * (1.0 + i as f64 * ROW),
                            font: make_font(em, "sans-serif", None),
                            color: color.clone(),
                            align: TextAlign::Left,
                            baseline: TextBaseline::Alphabetic,
                        });
                    }
                }
            }
        }
        out
    }

    /// 他每一行的框：上下重疊、或左右重疊而且上下只差一點（分數線）算同一行
    fn lines(&self) -> Vec<Area> {
        let boxes: Vec<Area> = self.written().iter().filter_map(Stroke::area).collect();
        let mut tall: Vec<f64> = boxes.iter().map(|b| b.h).collect();
        tall.sort_by(f64::total_cmp);
        // 一個字大概多高：取高的那一群
        let typ = tall
            .get(tall.len() * 3 / 4)
            .copied()
            .unwrap_or(0.0)
            .max(0.01);
        let (flat, mut rows): (Vec<Area>, Vec<Area>) =
            boxes.into_iter().partition(|b| b.h < 0.3 * typ);
        // 上下重疊算同一行
        rows = merge(rows, |a, b| {
            (a.y + a.h).min(b.y + b.h) - a.y.max(b.y) > 0.3 * a.h.min(b.h)
        });
        // 扁的（分數線、減號、點）：在某一行的高度裡就是那一行的；左右對得到而且很近的併在一起
        for f in flat {
            let joins = |a: &Area| {
                let mid = f.y + f.h / 2.0;
                let across = (a.x + a.w).min(f.x + f.w) - a.x.max(f.x);
                let apart = (a.y - (f.y + f.h)).max(f.y - (a.y + a.h));
                // 小數點常常點得比那一行的底低一點
                let slack = 0.2 * typ;
                (mid >= a.y - slack && mid <= a.y + a.h + slack && -across < 1.5 * typ)
                    || (across > 0.0 && apart < 0.6 * typ)
            };
            let (with, rest): (Vec<Area>, Vec<Area>) = rows.into_iter().partition(joins);
            rows = rest;
            rows.push(with.into_iter().fold(f, Area::join));
        }
        rows.sort_by(|a, b| a.y.total_cmp(&b.y));
        rows.truncate(MAX_LINES);
        rows.into_iter().map(Area::thick).collect()
    }

    /// 給模型看的圖，只含提筆寫完的。他沒寫東西回 None。她的純文字不畫（沒有中文字型，那句本來就在對話裡）
    pub fn export(&self) -> Option<Export> {
        let mine = self
            .written()
            .iter()
            .filter_map(Stroke::area)
            .reduce(Area::join)?;
        // 先在 BOARD_PX 寬的板子上排，再量要裁哪一塊
        let ink = Ink {
            me: 0x000000,
            her: 0x1d4ed8,
        };
        let marks = self.mark_prims(BOARD_PX, ink.her);
        let all = match bounds(&marks) {
            Some(b) => mine.join(Area {
                x: b.x / BOARD_PX,
                y: b.y / BOARD_PX,
                w: b.w / BOARD_PX,
                h: b.h / BOARD_PX,
            }),
            None => mine,
        };
        let (x, y) = ((all.x - MARGIN).max(0.0), (all.y - MARGIN).max(0.0));
        let crop = Area {
            x,
            y,
            w: (all.x + all.w + MARGIN).min(1.0) - x,
            h: all.y + all.h + MARGIN - y,
        };
        let ppr = BOARD_PX.min(LONG_SIDE / crop.w.max(crop.h));
        let (pw, ph) = (
            (crop.w * ppr).round().clamp(1.0, LONG_SIDE) as u32,
            (crop.h * ppr).round().clamp(1.0, LONG_SIDE) as u32,
        );
        let mut map = tiny_skia::Pixmap::new(pw, ph)?;
        map.fill(tiny_skia::Color::WHITE);
        let at =
            tiny_skia::Transform::from_translate((-crop.x * ppr) as f32, (-crop.y * ppr) as f32);
        // 縮得很小的長板子線也要看得到
        let width = (ppr * PEN).max(2.5);
        let black = css(ink.me);
        for s in self.written() {
            for p in ribbon(&s.pts, ppr, width, &black) {
                paint(&mut map, &p, ink.me, at);
            }
        }
        let her = at.pre_scale((ppr / BOARD_PX) as f32, (ppr / BOARD_PX) as f32);
        for p in &marks {
            paint(&mut map, p, ink.her, her);
        }
        Some(Export {
            png: map.encode_png().ok()?,
            crop,
            lines: self.lines(),
            revision: self.revision,
        })
    }
}

/// 圖上的筆多粗（板寬比例）
const PEN: f64 = 0.006;

/// 換行後的行距（字高的幾倍）
const ROW: f64 = 1.3;

fn merge(mut boxes: Vec<Area>, same: impl Fn(&Area, &Area) -> bool) -> Vec<Area> {
    loop {
        let mut out: Vec<Area> = Vec::new();
        for b in &boxes {
            match out.iter_mut().find(|a| same(a, b)) {
                Some(a) => *a = a.join(*b),
                None => out.push(*b),
            }
        }
        let done = out.len() == boxes.len();
        boxes = out;
        if done {
            return boxes;
        }
    }
}

/// 她圈的離板邊至少多遠（畫面像素），夠放半條線
const RIM: f64 = 3.0;

/// 她的記號在寬 `w` 的板子上實際畫在哪（畫面像素）。畫、擦、算高度、裁圖都看這一個
fn place(m: &Mark, w: f64) -> Area {
    // 放不下就往左移
    let left = |x: f64, width: f64| (x * w).min(w - width).max(0.0);
    match m {
        Mark::Circle(a) => {
            // 比框大一圈，不壓到字；靠著板邊的收在板子裡，線不被切掉
            let (cx, cy) = ((a.x + a.w / 2.0) * w, (a.y + a.h / 2.0) * w);
            let (rx, ry) = (a.w * w * 0.6 + 4.0, a.h * w * 0.7 + 4.0);
            let (x, y) = ((cx - rx).max(RIM), (cy - ry).max(RIM));
            Area {
                x,
                y,
                w: ((cx + rx).min(w - RIM) - x).max(0.0),
                h: cy + ry - y,
            }
        }
        Mark::Tex(t, Some(d)) => {
            // 太寬就縮小
            let em = t.em(w).min(w / d.width.max(0.1));
            Area {
                x: left(t.x, d.width * em),
                y: t.y * w,
                w: d.width * em,
                h: (d.up + d.down) * em,
            }
        }
        Mark::Tex(t, None) | Mark::Text(t) => {
            let em = t.em(w);
            let (width, rows) = wrap(&t.said, t.x * w, w, em);
            Area {
                x: left(t.x, width),
                y: t.y * w,
                w: width,
                h: em * (1.3 + (rows.len() - 1) as f64 * ROW),
            }
        }
    }
}

fn ratio(x: f64, y: f64, w: f64) -> Option<(f64, f64)> {
    (w.is_finite() && w > 0.0 && x.is_finite() && y.is_finite())
        .then(|| ((x / w).clamp(0.0, 1.0), (y / w).clamp(0.0, MAX_Y)))
}

/// 後端回的一個記號：`circle{x,y,w,h}`、`tex{x,y,s,tex}`、`text{x,y,s,text}`，`s` 是字高
fn mark(v: &Value, typeset: bool) -> Option<Mark> {
    let num = |k: &str, max: f64| v[k].as_f64().filter(|n| (0.0..=max).contains(n));
    let (x, y) = (num("x", 1.0)?, num("y", MAX_Y)?);
    let words = |k: &str, max: usize| {
        let said = v[k]
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.chars().count() <= max)?;
        let s = num("s", 1.0).filter(|&s| s > 0.0)?;
        Some(Words {
            x,
            y,
            s,
            said: said.into(),
        })
    };
    match v["kind"].as_str()? {
        "circle" => Some(Mark::Circle(Area {
            x,
            y,
            w: num("w", 1.0)?,
            h: num("h", 10.0)?,
        })),
        "tex" => {
            let t = words("tex", 200)?;
            // 排出來大得離譜的（\rule{900em}…）照原文寫
            let drawn = typeset
                .then(|| outline(&t.said))
                .flatten()
                .filter(|d| d.width <= 60.0 && d.up + d.down <= 20.0);
            Some(Mark::Tex(t, drawn))
        }
        "text" => Some(Mark::Text(words("text", 80)?)),
        _ => None,
    }
}

/// 他的一筆：寫得慢粗、快細。同一個寬度的一段是一條線，寬度變了接下一條；
/// 起點、終點、急轉彎另外蓋圓點（GPUI 畫線不理圓頭，一點的筆畫會不見）。
/// 寬度只看已經寫過的點，所以寫下去的部分之後不會再變。
/// 線是兩點中間的二次曲線，手抖的折角變圓
fn ribbon(pts: &[(f64, f64, u64)], w: f64, base: f64, color: &str) -> Vec<Prim> {
    let Some(&first) = pts.first() else {
        return Vec::new();
    };
    let start = (first.0 * w, first.1 * w);
    if pts.len() == 1 {
        return vec![dot(start, base * TAP, color)];
    }
    // 寬度是 base 的幾倍；兩點時間一樣（讀不到時間）就沿用前一段
    let pace = |i: usize, before: f64| {
        let (a, b) = (pts[i - 1], pts[i]);
        match b.2.saturating_sub(a.2) {
            0 => before,
            dt => {
                let speed = (b.0 - a.0).hypot(b.1 - a.1) / dt as f64;
                let k = ((speed - SLOW) / (FAST - SLOW)).clamp(0.0, 1.0);
                THICK + (THIN - THICK) * k
            }
        }
    };
    let mut target = pace(1, 1.0);
    let mut width = base * target;
    let mut out = vec![dot(start, width, color)];
    let mut run = vec![PathOp::MoveTo(start.0, start.1)];
    let (mut drawn, mut at, mut heading) = (width, start, None);
    let mut line = |to: (f64, f64), want: f64, out: &mut Vec<Prim>| {
        let (dx, dy) = (to.0 - at.0, to.1 - at.1);
        let len = dx.hypot(dy);
        if len <= 0.0 {
            return;
        }
        // 走過幾倍線寬才追上新寬度，不然一節一節的
        width += (base * want - width) * (len / (base * EASE)).min(1.0);
        let turn = dy.atan2(dx);
        let sharp = heading.is_some_and(|h: f64| (turn - h).cos() < CORNER);
        if sharp || (width - drawn).abs() > base * STEP {
            let next = if sharp {
                vec![PathOp::MoveTo(at.0, at.1)]
            } else {
                overlap(&run, base)
            };
            out.push(stroke(
                std::mem::replace(&mut run, next),
                color.into(),
                drawn,
            ));
            if sharp {
                out.push(dot(at, drawn, color));
            }
            drawn = width;
        }
        run.push(PathOp::LineTo(to.0, to.1));
        (at, heading) = (to, Some(turn));
    };
    // 相鄰兩點的中點之間接二次曲線，原本的點當控制點
    let p = |i: usize| (pts[i].0 * w, pts[i].1 * w);
    let mid = |a: (f64, f64), b: (f64, f64)| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    let mut from = start;
    for i in 1..pts.len() - 1 {
        target = pace(i, target);
        let (c, to) = (p(i), mid(p(i), p(i + 1)));
        for k in 1..=6 {
            let t = f64::from(k) / 6.0;
            let u = 1.0 - t;
            let x = u * u * from.0 + 2.0 * u * t * c.0 + t * t * to.0;
            let y = u * u * from.1 + 2.0 * u * t * c.1 + t * t * to.1;
            line((x, y), target, &mut out);
        }
        from = to;
    }
    target = pace(pts.len() - 1, target);
    let end = p(pts.len() - 1);
    line(end, target, &mut out);
    out.push(stroke(run, color.into(), drawn));
    out.push(dot(end, drawn, color));
    out
}

/// 上一段的尾巴，下一段從這裡起：平頭線（GPUI）兩段只碰在一點會有白縫
fn overlap(run: &[PathOp], len: f64) -> Vec<PathOp> {
    let mut tail: Vec<(f64, f64)> = Vec::new();
    let mut far = 0.0;
    for op in run.iter().rev() {
        let (PathOp::MoveTo(x, y) | PathOp::LineTo(x, y)) = *op else {
            break;
        };
        if let Some(&(px, py)) = tail.last() {
            far += (x - px).hypot(y - py);
        }
        tail.push((x, y));
        if far >= len {
            break;
        }
    }
    tail.iter()
        .rev()
        .enumerate()
        .map(|(i, &(x, y))| {
            if i == 0 {
                PathOp::MoveTo(x, y)
            } else {
                PathOp::LineTo(x, y)
            }
        })
        .collect()
}

/// 實心圓點（多邊形，任何填色規則都一樣）
fn dot((x, y): (f64, f64), width: f64, color: &str) -> Prim {
    const SIDES: u32 = 16;
    let mut path: Vec<PathOp> = (0..SIDES)
        .map(|i| {
            let t = f64::from(i) / f64::from(SIDES) * TAU;
            let (x, y) = (x + width / 2.0 * t.cos(), y + width / 2.0 * t.sin());
            if i == 0 {
                PathOp::MoveTo(x, y)
            } else {
                PathOp::LineTo(x, y)
            }
        })
        .collect();
    path.push(PathOp::Close);
    Prim::Fill {
        path,
        color: color.into(),
    }
}

fn curve(out: &mut Vec<PathOp>, at: impl Fn(f64) -> (f64, f64)) {
    for i in 1..=6 {
        let (x, y) = at(f64::from(i) / 6.0);
        out.push(PathOp::LineTo(x, y));
    }
}

fn stroke(path: Vec<PathOp>, color: String, width: f64) -> Prim {
    Prim::Stroke {
        path,
        color,
        width,
        dash: Vec::new(),
        cap: LineCap::Round,
    }
}

fn draw_tex(out: &mut Vec<Prim>, d: &Drawn, left: f64, base: f64, em: f64, color: &str) {
    let p = |x: f64, y: f64| (left + x * em, base + y * em);
    let path = |segs: &[Seg]| {
        let mut out: Vec<PathOp> = Vec::new();
        let mut at = p(0.0, 0.0);
        for s in segs {
            match *s {
                Seg::Move(x, y) => {
                    at = p(x, y);
                    out.push(PathOp::MoveTo(at.0, at.1));
                }
                Seg::Line(x, y) => {
                    at = p(x, y);
                    out.push(PathOp::LineTo(at.0, at.1));
                }
                Seg::Quad(cx, cy, x, y) => {
                    let (c, to) = (p(cx, cy), p(x, y));
                    curve(&mut out, |t| {
                        let u = 1.0 - t;
                        (
                            u * u * at.0 + 2.0 * u * t * c.0 + t * t * to.0,
                            u * u * at.1 + 2.0 * u * t * c.1 + t * t * to.1,
                        )
                    });
                    at = to;
                }
                Seg::Cubic(ax, ay, bx, by, x, y) => {
                    let (a, b, to) = (p(ax, ay), p(bx, by), p(x, y));
                    curve(&mut out, |t| {
                        let u = 1.0 - t;
                        let (k0, k1, k2, k3) =
                            (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                        (
                            k0 * at.0 + k1 * a.0 + k2 * b.0 + k3 * to.0,
                            k0 * at.1 + k1 * a.1 + k2 * b.1 + k3 * to.1,
                        )
                    });
                    at = to;
                }
                Seg::Close => out.push(PathOp::Close),
            }
        }
        out
    };
    for shape in &d.shapes {
        out.push(match shape {
            Shape::Fill(segs) => Prim::Fill {
                path: path(segs),
                color: color.into(),
            },
            Shape::Stroke(segs, width) => stroke(path(segs), color.into(), width * em),
        });
    }
}

/// 照字寬估著換行（中文一個字 1 em、其他 0.55）。回 (最寬那行的寬, 每一行)
fn wrap(said: &str, x: f64, w: f64, em: f64) -> (f64, Vec<String>) {
    let wide = |c: char| if c.is_ascii() { 0.55 } else { 1.0 };
    let total: f64 = said.chars().map(wide).sum();
    let x = x.min(w - total * em).max(0.0);
    let room = ((w - x) / em).max(1.0);
    let mut rows = vec![String::new()];
    let (mut used, mut widest) = (0.0, 0.0_f64);
    for c in said.chars() {
        if c == '\n' || used + wide(c) > room {
            rows.push(String::new());
            used = 0.0;
        }
        if c != '\n' {
            used += wide(c);
            widest = widest.max(used);
            if let Some(r) = rows.last_mut() {
                r.push(c);
            }
        }
    }
    (widest * em, rows)
}

fn css(c: u32) -> String {
    format!("#{:06x}", c & 0xff_ffff)
}

/// 線和填色蓋到的範圍（像素；字不算）
fn bounds(prims: &[Prim]) -> Option<Area> {
    prims
        .iter()
        .filter_map(|p| match p {
            Prim::Stroke { path, .. } | Prim::Fill { path, .. } => Some(path),
            _ => None,
        })
        .flatten()
        .filter_map(|op| match op {
            PathOp::MoveTo(x, y) | PathOp::LineTo(x, y) => Some(Area::point(*x, *y)),
            _ => None,
        })
        .reduce(Area::join)
}

fn paint(map: &mut tiny_skia::Pixmap, prim: &Prim, color: u32, at: tiny_skia::Transform) {
    let (path, width) = match prim {
        Prim::Stroke { path, width, .. } => (path, Some(*width)),
        Prim::Fill { path, .. } => (path, None),
        _ => return,
    };
    let mut b = tiny_skia::PathBuilder::new();
    for op in path {
        match *op {
            PathOp::MoveTo(x, y) => b.move_to(x as f32, y as f32),
            PathOp::LineTo(x, y) => b.line_to(x as f32, y as f32),
            PathOp::Close => b.close(),
            _ => {}
        }
    }
    let Some(path) = b.finish() else { return };
    let mut p = tiny_skia::Paint::default();
    let v = |s: u32| ((color >> s) & 0xff) as u8;
    p.set_color_rgba8(v(16), v(8), v(0), 255);
    p.anti_alias = true;
    match width {
        Some(width) => {
            let line = tiny_skia::Stroke {
                width: width as f32,
                line_cap: tiny_skia::LineCap::Round,
                line_join: tiny_skia::LineJoin::Round,
                ..Default::default()
            };
            map.stroke_path(&path, &p, &line, at, None);
        }
        None => map.fill_path(&path, &p, tiny_skia::FillRule::Winding, at, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: f64 = 400.0;
    const INK: Ink = Ink {
        me: 0x111111,
        her: 0x2222ee,
    };

    fn write(pad: &mut Pad, pts: &[(f64, f64)]) {
        pad.down(pts[0].0, pts[0].1, 0, W, Tool::Pen);
        for (i, p) in pts.iter().enumerate().skip(1) {
            pad.drag(p.0, p.1, i as u64 * 10, W);
        }
        pad.up();
    }

    fn pixels(png: &[u8]) -> image::RgbImage {
        image::load_from_memory(png).unwrap().to_rgb8()
    }

    #[test]
    fn 寫_擦_退_清() {
        let mut p = Pad::new("b", "d");
        write(&mut p, &[(10.0, 10.0), (100.0, 10.0)]);
        write(&mut p, &[(10.0, 60.0), (100.0, 60.0)]);
        // 劃得快：兩個點跨過第一筆也要擦到
        p.down(50.0, 35.0, 0, W, Tool::Eraser);
        assert_eq!(p.strokes.len(), 2);
        assert!(p.drag(50.0, 0.0, 1, W));
        p.up();
        assert_eq!(p.strokes.len(), 1);
        assert!(p.undo());
        assert_eq!(p.strokes[0].id, "d-1", "放回原本的順序");
        p.clear();
        assert!(p.is_empty());
        assert!(p.undo());
        assert_eq!(p.strokes.len(), 2);
        assert!(p.can_undo() && p.undo() && p.undo());
        assert!(!p.can_undo() && !p.undo());
        p.down(5.0, 5.0, 0, W, Tool::Pen);
        assert!(p.can_undo(), "寫到一半的也退得掉");
        p.up();
        assert!(p.undo() && !p.can_undo());
        assert!(p.is_empty() && p.export().is_none());
        // 寫到一半改成捲動
        p.down(1.0, 1.0, 0, W, Tool::Pen);
        p.cancel();
        assert!(p.is_empty() && !p.undo());
    }

    #[test]
    fn 匯出白底黑字裁掉空白() {
        let mut p = Pad::new("b", "d");
        write(&mut p, &[(100.0, 100.0), (300.0, 100.0)]);
        let e = p.export().unwrap();
        assert!((e.crop.x - (0.25 - MARGIN)).abs() < 1e-9, "{:?}", e.crop);
        let img = pixels(&e.png);
        assert!(img.width() <= 1568 && img.height() <= 1568);
        assert_eq!(img.get_pixel(0, 0).0, [255, 255, 255]);
        let (mx, my) = (img.width() / 2, img.height() / 2);
        assert_eq!(img.get_pixel(mx, my).0, [0, 0, 0]);
        // 很長的板子：長邊壓在 1568 內
        write(&mut p, &[(100.0, 3000.0), (200.0, 3000.0)]);
        let img = pixels(&p.export().unwrap().png);
        assert_eq!(img.height(), 1568);
    }

    #[test]
    fn 寫到一半不匯出_提筆後版次不同_可以丟到背景() {
        fn send<T: Send + Clone>() {}
        send::<Pad>();
        let mut p = Pad::new("b", "d");
        p.down(10.0, 10.0, 0, W, Tool::Pen);
        assert!(p.export().is_none());
        p.up();
        write(&mut p, &[(10.0, 300.0), (20.0, 300.0)]);
        p.down(350.0, 600.0, 0, W, Tool::Pen);
        let half = p.clone().export().unwrap();
        assert_eq!(half.lines.len(), 2);
        assert!(half.crop.y + half.crop.h < 1.0, "{:?}", half.crop);
        p.up();
        let whole = p.export().unwrap();
        assert_eq!(whole.lines.len(), 3);
        assert_ne!(whole.revision, half.revision);
    }

    #[test]
    fn 太大的草稿和記號不收() {
        let line = |n: usize| {
            let pts = vec!["[0.5,0.5,0]"; n].join(",");
            format!(r#"{{"id":"d-1","pts":[{pts}]}}"#)
        };
        let saved = |lines: Vec<String>| format!(r#"{{"id":"b","strokes":[{}]}}"#, lines.join(","));
        assert!(Pad::load(&saved(vec![line(MAX_POINTS); 50]), "d").is_some());
        assert!(Pad::load(&saved(vec![line(MAX_POINTS); 51]), "d").is_none());
        assert!(Pad::load(&saved(vec![line(MAX_POINTS + 1)]), "d").is_none());
        let mut p = Pad::new("b", "d");
        let long = "a".repeat(201);
        let n = p.set_marks(&json!([
            {"kind":"tex","x":0.1,"y":0.1,"s":0.04,"tex":long},
            {"kind":"circle","x":"NaN","y":0.1,"w":0.1,"h":0.1},
            {"kind":"circle","x":0.1,"y":1e9,"w":0.1,"h":0.1},
            {"kind":"tex","x":0.1,"y":0.1,"s":0.04,"tex":"\\rule{900em}{900em}"}
        ]));
        assert_eq!(n, 1);
        assert!(p.height(W) < 2.0 * W);
    }

    #[test]
    fn 她的記號_壞的丟掉_畫得出來() {
        let mut p = Pad::new("b", "d");
        write(&mut p, &[(40.0, 40.0), (80.0, 40.0)]);
        let n = p.set_marks(&json!([
            {"kind":"circle","x":0.1,"y":0.05,"w":0.1,"h":0.05},
            {"kind":"tex","x":0.9,"y":0.3,"s":0.05,"tex":"\\frac{a}{b}+\\sqrt{x}"},
            {"kind":"text","x":0.1,"y":0.6,"s":0.04,"text":"這裡少一個負號"},
            {"kind":"text","x":2.0,"y":0.1,"s":0.04,"text":"出界"},
            {"kind":"tex","x":0.1,"y":0.1,"s":0.04,"tex":""},
            {"kind":"text","x":0.1,"y":0.1,"text":"沒有字高"},
            {"kind":"rect","x":0.1,"y":0.1}
        ]));
        assert_eq!(n, 3);
        let prims = p.prims(W, &INK);
        let b = bounds(&prims).unwrap();
        assert!(b.x >= -8.0 && b.x + b.w <= W + 1e-6, "{b:?}");
        assert!(
            prims.iter().any(|p| matches!(p, Prim::Fill { .. })),
            "式子排成線條"
        );
        assert!(p.height(W) > 0.6 * W);
        let img = pixels(&p.export().unwrap().png);
        assert!(
            img.pixels().any(|c| c.0[2] > 150 && c.0[0] < 80),
            "她的是藍色"
        );
        // 中文式子排不出來：照原文寫
        p.set_marks(&json!([{"kind":"tex","x":0.1,"y":0.1,"s":0.04,"tex":"\\frac{"}]));
        assert!(p
            .prims(W, &INK)
            .iter()
            .any(|p| matches!(p, Prim::Text { .. })));
    }

    #[test]
    fn 分行_分數是一行() {
        let mut p = Pad::new("b", "d");
        // 分子、分數線、分母
        write(&mut p, &[(100.0, 20.0), (130.0, 45.0)]);
        write(&mut p, &[(80.0, 55.0), (160.0, 55.0)]);
        write(&mut p, &[(100.0, 65.0), (130.0, 90.0)]);
        // 下一行
        write(&mut p, &[(20.0, 160.0), (60.0, 190.0)]);
        let lines = p.export().unwrap().lines;
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].y < lines[1].y);
    }

    #[test]
    fn 後端回的那一段收得下() {
        // PR #7074 的格式：s 是字高
        let said = r#"[{"kind":"tex","x":0.1,"y":0.2,"s":0.05,"tex":"x=1"},
            {"kind":"text","x":0.1,"y":0.3,"s":0.05,"text":"這裡"},
            {"kind":"circle","x":0.1,"y":0.1,"w":0.2,"h":0.05}]"#;
        let mut p = Pad::new("b", "d");
        assert_eq!(p.set_marks(&serde_json::from_str(said).unwrap()), 3);
        let prims = p.prims(W, &INK);
        assert!(prims.iter().any(|p| matches!(p, Prim::Fill { .. })));
        assert!(prims
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text == "這裡")));
    }

    #[test]
    fn 她圈靠著板邊的_線不被切掉也不壓到字() {
        let mut p = Pad::new("b", "d");
        let marks = json!([{"kind": "circle", "x": 0.06, "y": 0.06, "w": 0.88, "h": 0.2}]);
        assert_eq!(p.set_marks(&marks), 1);
        for w in [348.0, 900.0] {
            for prim in p.prims(w, &INK) {
                let Prim::Stroke { path, width, .. } = prim else {
                    panic!("圈是線");
                };
                for op in path {
                    let (PathOp::MoveTo(x, y) | PathOp::LineTo(x, y)) = op else {
                        continue;
                    };
                    let r = width / 2.0;
                    assert!(x >= r && x <= w - r && y >= r, "{w}：{x}, {y}");
                    let inside = |v: f64, from: f64, to: f64| v > from * w && v < to * w;
                    assert!(
                        !(inside(x, 0.06, 0.94) && inside(y, 0.06, 0.26)),
                        "{w}：{x}, {y}"
                    );
                }
            }
        }
    }

    #[test]
    fn 剛寫的捲得到() {
        let mut p = Pad::new("b", "p");
        assert_eq!(p.reveal(400.0, 30.0, 100.0, false), 30.0, "空的不動");
        p.down(10.0, 300.0, 0, 400.0, Tool::Pen);
        p.drag(60.0, 340.0, 16, 400.0);
        p.up();
        assert_eq!(p.reveal(400.0, 0.0, 400.0, false), 0.0, "看得到就不動");
        let top = p.reveal(400.0, 0.0, 100.0, false);
        assert!(top <= 288.0 && top + 100.0 >= 340.0, "{top}");
        let marks = json!([{"kind": "circle", "x": 0.1, "y": 0.1, "w": 0.2, "h": 0.1},
            {"kind": "text", "x": 0.1, "y": 1.5, "s": 0.05, "text": "這裡"}]);
        assert_eq!(p.set_marks(&marks), 2);
        let top = p.reveal(400.0, 0.0, 100.0, true);
        assert!(
            top <= 600.0 && top + 100.0 >= 620.0,
            "放不下先看她寫的字：{top}"
        );
        let circle = json!([{"kind": "circle", "x": 0.1, "y": 0.1, "w": 0.2, "h": 0.5}]);
        let mut only = p.clone();
        assert_eq!(only.set_marks(&circle), 1);
        let top = only.reveal(400.0, 500.0, 100.0, true);
        assert!(top < 40.0, "只有圈又放不下，先看上面：{top}");
        let tall = p.hers_tall(400.0);
        let top = p.reveal(400.0, 0.0, tall, true);
        assert_eq!(p.reveal(400.0, top, tall, true), top, "這麼高就放得下");
    }

    #[test]
    fn 她寫的_高度算得到_畫在哪就擦哪() {
        let w = 1000.0;
        let long = "字".repeat(80);
        let mut p = Pad::new("b", "d");
        p.set_marks(&json!([{"kind":"text","x":0.0,"y":0.32,"s":0.04,"text":long}]));
        let bottom = p
            .prims(w, &INK)
            .iter()
            .filter_map(|p| match p {
                Prim::Text { y, .. } => Some(*y),
                _ => None,
            })
            .fold(0.0, f64::max);
        assert!(p.height(w) >= bottom, "{bottom} {}", p.height(w));
        // 靠右會往左移：照畫出來的位置擦得到
        for said in [
            json!({"kind":"text","x":0.9,"y":0.2,"s":0.04,"text":"這裡少一個負號"}),
            json!({"kind":"tex","x":0.9,"y":0.2,"s":0.04,"tex":"a+b+c+d+e+f+g"}),
        ] {
            for at in [0.05, 0.3, 0.5, 0.7, 0.95] {
                assert_eq!(p.set_marks(&json!([said])), 1);
                let a = place(&p.marks[0], w);
                p.down(a.x + a.w * at, a.y + a.h / 2.0, 0, w, Tool::Eraser);
                p.up();
                assert!(p.marks.is_empty(), "{said} {at}");
            }
        }
    }

    #[test]
    fn 寬板子的三行不併成一行() {
        for (w, gap) in [(900.0, 24.0), (400.0, 12.0)] {
            let mut p = Pad::new("b", "d");
            for i in 0..3 {
                let top = 20.0 + f64::from(i) * (40.0 + gap);
                for x in [50.0, 100.0] {
                    p.down(x, top, 0, w, Tool::Pen);
                    p.drag(x + 30.0, top + 40.0, 1, w);
                    p.up();
                }
            }
            assert_eq!(p.export().unwrap().lines.len(), 3, "{w}");
        }
    }

    #[test]
    fn debug_只印數量_壞序號不收() {
        let mut p = Pad::new("b", "d");
        write(&mut p, &[(12.0, 34.0), (56.0, 78.0)]);
        p.set_marks(&json!([{"kind":"text","x":0.1,"y":0.5,"s":0.04,"text":"秘密"}]));
        assert_eq!(format!("{p:?}"), "Pad(1 strokes, 1 marks, revision 4)");
        let bad = r#"{"id":"b","strokes":[{"id":"d-18446744073709551615","pts":[[0,0,0]]}]}"#;
        assert!(Pad::load(bad, "d").is_none());
    }

    #[test]
    fn 匯出的_debug_不印圖() {
        let mut p = Pad::new("b", "d");
        write(&mut p, &[(12.0, 34.0), (56.0, 78.0)]);
        let said = format!("{:?}", p.export().unwrap());
        assert!(said.len() < 100 && said.contains("1 lines"), "{said}");
    }

    #[test]
    fn 記號的上限_字高() {
        let mut p = Pad::new("b", "d");
        let text = |said: String, s: f64| json!({"kind":"text","x":0.1,"y":0.1,"s":s,"text":said});
        let many: Vec<Value> = (0..9).map(|_| text("好".into(), 0.04)).collect();
        assert_eq!(p.set_marks(&json!(many)), MAX_MARKS);
        assert_eq!(p.set_marks(&json!([text("字".repeat(80), 0.04)])), 1);
        assert_eq!(p.set_marks(&json!([text("字".repeat(81), 0.04)])), 0);
        let height = |p: &mut Pad, s: f64| {
            p.set_marks(&json!([text("好".into(), s)]));
            place(&p.marks[0], 1000.0).h
        };
        let (small, big) = (height(&mut p, 0.04), height(&mut p, 0.08));
        assert!((big / small - 2.0).abs() < 1e-9, "{small} {big}");
        // 排版時間用完：照原文寫
        let tex = json!([{"kind":"tex","x":0.1,"y":0.1,"s":0.04,"tex":"x^2"}]);
        p.set_marks_within(&tex, Duration::ZERO);
        assert!(matches!(p.marks[0], Mark::Tex(_, None)));
        p.set_marks(&tex);
        assert!(matches!(p.marks[0], Mark::Tex(_, Some(_))));
    }

    #[test]
    fn 低一點的小數點還是同一行() {
        let mut p = Pad::new("b", "d");
        write(&mut p, &[(20.0, 20.0), (40.0, 60.0)]);
        write(&mut p, &[(52.0, 62.0), (53.0, 62.0)]);
        write(&mut p, &[(64.0, 20.0), (84.0, 60.0)]);
        assert_eq!(p.export().unwrap().lines.len(), 1);
    }

    fn timed(ms: u64) -> Vec<Prim> {
        let mut pad = Pad::new("b", "me");
        pad.down(20.0, 50.0, 0, W, Tool::Pen);
        for i in 1..=30u64 {
            pad.drag(20.0 + 10.0 * i as f64, 50.0, ms * i, W);
        }
        pad.up();
        pad.prims(W, &INK)
    }

    fn widths(prims: &[Prim]) -> Vec<f64> {
        prims
            .iter()
            .filter_map(|p| match p {
                Prim::Stroke { width, .. } => Some(*width),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn 慢的粗快的細_時間讀不到是原寬() {
        let base = 2.0;
        let slow = widths(&timed(200));
        let fast = widths(&timed(8));
        let none = widths(&timed(0));
        assert!(
            slow.iter().all(|w| (w - base * THICK).abs() < 1e-9),
            "{slow:?}"
        );
        assert!(
            fast.iter().all(|w| (w - base * THIN).abs() < 1e-9),
            "{fast:?}"
        );
        assert!(none.iter().all(|w| (w - base).abs() < 1e-9), "{none:?}");
    }

    #[test]
    fn 寬度慢慢變_寫下去的部分不再改() {
        let mut pad = Pad::new("b", "me");
        pad.down(20.0, 50.0, 0, W, Tool::Pen);
        let mut t = 0;
        let mut before = Vec::new();
        for i in 1..=40u64 {
            // 前半慢、後半快
            t += if i <= 20 { 200 } else { 4 };
            pad.drag(20.0 + 9.0 * i as f64, 50.0, t, W);
            let w = widths(&pad.prims(W, &INK));
            // 最後一段還在長，前面的不動
            let kept = before.len().max(1) - 1;
            assert_eq!(w[..kept], before[..kept]);
            before = w;
        }
        assert!(before.len() > 3, "{before:?}");
        assert!(
            before.windows(2).all(|s| (s[0] - s[1]).abs() < 0.5),
            "{before:?}"
        );
        assert!(before[0] > before[before.len() - 1]);
    }

    #[test]
    fn 換段的地方疊在一起() {
        let mut pad = Pad::new("b", "me");
        pad.down(20.0, 50.0, 0, W, Tool::Pen);
        let mut t = 0;
        for i in 1..=40u64 {
            t += if i <= 20 { 200 } else { 4 };
            pad.drag(20.0 + 9.0 * i as f64, 50.0, t, W);
        }
        pad.up();
        let runs: Vec<Vec<f64>> = pad
            .prims(W, &INK)
            .iter()
            .filter_map(|p| match p {
                Prim::Stroke { path, .. } => Some(path),
                _ => None,
            })
            .map(|path| {
                assert!(matches!(path[0], PathOp::MoveTo(..)), "{path:?}");
                path.iter()
                    .map(|op| match *op {
                        PathOp::MoveTo(x, _) | PathOp::LineTo(x, _) => x,
                        _ => panic!("{op:?}"),
                    })
                    .collect()
            })
            .collect();
        assert!(runs.len() > 3);
        for s in runs.windows(2) {
            // 往右寫的一橫：下一段的起點在上一段終點左邊至少一個線寬
            assert!(s[0][s[0].len() - 1] - s[1][0] >= 2.0 - 1e-9, "{s:?}");
        }
    }

    #[test]
    fn 點一下是實心圓_兩端和急轉彎有圓頭() {
        let fills = |p: &[Prim]| p.iter().filter(|p| matches!(p, Prim::Fill { .. })).count();
        let mut pad = Pad::new("b", "me");
        write(&mut pad, &[(50.0, 50.0)]);
        let prims = pad.prims(W, &INK);
        assert_eq!((prims.len(), fills(&prims)), (1, 1));
        let mut pad = Pad::new("b", "me");
        write(&mut pad, &[(20.0, 20.0), (120.0, 20.0)]);
        assert_eq!(fills(&pad.prims(W, &INK)), 2);
        let mut pad = Pad::new("b", "me");
        write(&mut pad, &[(20.0, 20.0), (120.0, 20.0), (20.0, 26.0)]);
        assert!(fills(&pad.prims(W, &INK)) > 2);
    }

    #[test]
    fn 草稿讀回() {
        let mut p = Pad::new("b", "d");
        write(&mut p, &[(10.0, 10.0), (100.0, 30.0)]);
        p.set_marks(&json!([{"kind":"text","x":0.1,"y":0.5,"s":0.04,"text":"好"}]));
        let mut q = Pad::load(&p.save(), "d").unwrap();
        assert_eq!(q.save(), p.save());
        write(&mut q, &[(10.0, 90.0)]);
        assert_eq!(q.strokes[1].id, "d-2");
        for bad in [
            "",
            "{}",
            r#"{"id":"b","strokes":[{"id":"d-1","pts":[[2,0,0]]}]}"#,
        ] {
            assert!(Pad::load(bad, "d").is_none(), "{bad}");
        }
    }
}
