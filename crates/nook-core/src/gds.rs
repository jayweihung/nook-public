//! 晶片設計 7d：GDS 版圖檢視器的讀取層（#680；評估頁 1215-0005-Nook晶片設計工具評估 §1 版圖那列）。
//! core 讀檔、保留結構（cell）階層，照視窗從頂層往下走、算要畫的多邊形（太小的子結構畫成點），還有縮放平移的數學；
//! nook-draw 照 [`LayoutView`] 用 wgpu 畫，這裡的型別都是純資料，不露出 gdsii 的型別。
//!
//! 讀檔用 `gdsii` 0.3.0（MIT，2026-08 還在出版）：逐筆吐事件、不建整棵樹，依賴只有 thiserror 2 和
//! zerocopy 0.8，Cargo.lock 本來就有。`gds21` 穩定版 0.2.0 停在 2021、3.0 一直是 2023 的預發行，
//! 而且整包讀進自己的樹、拉 chrono／derive_builder／layout21utils 一串依賴，所以不用。
//!
//! 座標一律是資料庫單位（DB unit，整數；轉到頂層時旋轉、倍率照 KLayout 的做法四捨五入回格點），
//! y 朝上；畫面像素 y 朝下，換算用 [`Rect::px_to_db`]。

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};
use std::io::Read;
use std::path::Path;

use gdsii::parser::{Element, GdsEvent, GdsParser, Strans};
use gdsii::I32;

/// 檔案上限（外來檔，整個讀進記憶體再逐筆解）
pub const MAX_FILE: u64 = 1 << 30;
/// 檔裡存的多邊形加文字上限（不是攤平後的），超過的不讀、標 [`Layout::truncated`]
pub const MAX_SHAPES: usize = 5_000_000;
/// 檔裡存的頂點上限（每點 8 byte，約 320MB）
const MAX_POINTS: usize = 40_000_000;
/// 檔裡存的結構參照（SREF、AREF 各算一個）上限，每個約 100 byte
const MAX_REFS: usize = 5_000_000;
/// 一次 view 最多給幾個多邊形（超過的當點）、幾個文字（超過就不給）。
/// 真的 TT02 整顆晶片全圖有 60 萬個大於一像素的多邊形、50 萬個文字，複製和畫都慢
const MAX_VIEW_POLYGONS: usize = 200_000;
const MAX_VIEW_TEXTS: usize = 5_000;
/// 一次 view 最多看幾件事（結構擺放、陣列切段、多邊形），超過的照外框畫成點：
/// 擋疊了十億個的 AREF 這種檔，也讓每次 view 的時間有上限
const MAX_VIEW_WORK: usize = 10_000_000;
/// 一次 view 最多給幾個頂點（每點 8 byte，約 32MB）。多邊形數有上限還不夠：一個 BOUNDARY 可以有 8191 點，
/// 20 萬個 SREF 疊在一起就是 16 億點。真檔 TT02 全圖 20 萬個多邊形大多是矩形，約 80 萬點，留五倍
const MAX_VIEW_POINTS: usize = 4_000_000;
/// view 等著走的件數上限（每件約 170 byte，約 85MB），滿了新的直接畫成點：
/// A 擺 1000 個 B、B 擺 1000 個 C 全疊在視窗裡時，工作量上限到之前排著的會到千萬件
const MAX_VIEW_HEAP: usize = 500_000;

/// 一次 view 的各種上限（測試傳小的）
#[derive(Clone, Copy)]
struct Limits {
    polys: usize,
    points: usize,
    texts: usize,
    work: usize,
    heap: usize,
}

const LIMITS: Limits = Limits {
    polys: MAX_VIEW_POLYGONS,
    points: MAX_VIEW_POINTS,
    texts: MAX_VIEW_TEXTS,
    work: MAX_VIEW_WORK,
    heap: MAX_VIEW_HEAP,
};
/// TEXT 最多留幾個字（一筆最長約 64KB，view 每擺一次複製一份），多的截掉加「…」
const MAX_TEXT_CHARS: usize = 256;
/// 檔裡存的文字總位元組上限，超過的不讀、標 [`Layout::truncated`]
const MAX_TEXT_BYTES: usize = 64 << 20;
/// 結構、圖層種類的上限。每個結構都存一份「有哪些圖層」的位元（圖層數/64 個字），兩個數都不設限的話，
/// 幾十 MB 的檔就能配到好幾 GB。真的整顆晶片是幾千個結構、幾十個圖層
const MAX_CELLS: usize = 200_000;
const MAX_LAYERS: usize = 1_024;
/// 一個結構攤平後最多擺幾次，超過的當壞檔（一個 AREF 32767×32767 就超過）
const MAX_PLACED: u64 = 1_000_000_000;
/// 參照層數上限（讀檔時遞迴算外框，背景執行緒的堆疊也夠）
const MAX_DEPTH: usize = 256;

/// 資料庫座標的矩形（x0 ≤ x1、y0 ≤ y1）；也是畫面看到的範圍（視窗）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

/// 一個圖層：(layer, datatype)，攤平後有幾個多邊形、幾個文字（TEXT 的 texttype 當 datatype；照擺放次數算，沒真的攤平）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerInfo {
    pub layer: i16,
    pub datatype: i16,
    pub polygons: usize,
    pub texts: usize,
}

/// 視窗裡的一個多邊形：頂點是 `LayoutView::points[start..start + len]`，不重複最後一點（自己收尾）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewPolygon {
    /// [`Layout::layers`] 的索引
    pub layer: usize,
    pub start: usize,
    pub len: usize,
}

/// 比一個像素還小的多邊形或結構：同一個像素只留一個點，留圖層編號大的（通常是上層金屬，從上面看到的那層）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewDot {
    pub layer: usize,
    pub at: [i32; 2],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewText {
    pub layer: usize,
    pub at: [i32; 2],
    pub text: String,
}

/// [`Layout::view`] 給畫面的資料。座標是資料庫單位（i32），畫的時候先減 `window.x0/y0` 再轉 f32，
/// 不然大版圖放大後 f32 精度不夠
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutView {
    pub window: Rect,
    /// 一個像素幾個資料庫單位（視窗長寬比跟畫面不同時取大的那邊）
    pub db_per_px: f64,
    /// 一個資料庫單位是幾個 user unit、幾公尺（比例尺用）
    pub db_in_user: f64,
    pub db_in_meters: f64,
    pub points: Vec<[i32; 2]>,
    pub polygons: Vec<ViewPolygon>,
    pub dots: Vec<ViewDot>,
    pub texts: Vec<ViewText>,
    /// 視窗裡東西太多：超過上限的多邊形畫成點、文字整個不給、走不完的結構畫成點，畫面可以提示「放大看細節」
    pub crowded: bool,
}

/// 讀好的版圖。保留結構（cell）階層、不攤平：[`Layout::view`] 才照視窗從頂層往下走，
/// 畫面上太小的子結構不再往下、只畫成點（像 KLayout 畫外框），所以整顆晶片全圖也看得到全部輪廓
#[derive(Debug)]
pub struct Layout {
    pub lib_name: String,
    /// 頂層結構（沒被別的結構參照的），照檔裡的順序
    pub tops: Vec<String>,
    pub db_in_user: f64,
    pub db_in_meters: f64,
    /// 讀檔時有東西因為上限（多邊形、點、文字、參照數）沒讀進來，畫面要說「已截斷」
    pub truncated: bool,
    layers: Vec<LayerInfo>,
    cells: Vec<Cell>,
    top_ids: Vec<usize>,
    /// 每個結構含子結構的外框（結構自己的座標）；空的是 None
    cell_bb: Vec<Option<[f64; 4]>>,
    /// 每個結構含子結構有哪些圖層：第 i 個是 `has[i * words..][..words]` 的位元
    has: Vec<u64>,
    words: usize,
    bounds: Option<Rect>,
    /// 每個結構攤平後總共擺了幾次
    placed: Vec<u64>,
}

#[derive(Debug, Clone, Copy)]
struct Poly {
    layer: u32,
    start: u32,
    len: u32,
    /// x0, y0, x1, y1（結構自己的座標）
    bbox: [i32; 4],
}

impl Layout {
    /// 讀 GDS 檔：超過 1GB、壞檔、截斷、循環參照都回錯誤（給使用者看的中文）
    pub fn open(path: &Path) -> Result<Layout, String> {
        let f = std::fs::File::open(path).map_err(|e| format!("打不開 GDS 檔：{e}"))?;
        let size = f
            .metadata()
            .map_err(|e| format!("讀不到 GDS 檔：{e}"))?
            .len();
        if size > MAX_FILE {
            return Err(format!("GDS 檔 {} MB，超過 1GB 上限", size >> 20));
        }
        let mut bytes = Vec::with_capacity(size as usize);
        // 開了之後檔又變大也只讀到上限多一點
        f.take(MAX_FILE + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("讀不完 GDS 檔：{e}"))?;
        if bytes.len() as u64 > MAX_FILE {
            return Err("GDS 檔超過 1GB 上限".into());
        }
        Self::parse(&bytes)
    }

    /// 解記憶體裡的 GDS
    pub fn parse(bytes: &[u8]) -> Result<Layout, String> {
        // gdsii 碰到壞檔可能 panic（wave 對 wellen 也這樣接）
        let l = std::panic::catch_unwind(|| parse_limited(bytes, MAX_SHAPES))
            .unwrap_or_else(|_| Err("GDS 檔壞了，讀不了".into()))?;
        if l.placed.iter().any(|&n| n > MAX_PLACED) {
            return Err(format!("GDS 檔有結構重複擺超過 {MAX_PLACED} 次"));
        }
        Ok(l)
    }

    /// 圖層清單，照 (layer, datatype) 排；[`ViewPolygon::layer`] 等是這裡的索引
    pub fn layers(&self) -> &[LayerInfo] {
        &self.layers
    }

    /// 頂層以外用到的結構和攤平後擺了幾次，多的在前
    pub fn used(&self) -> Vec<(&str, u64)> {
        let mut v: Vec<(&str, u64)> = (self.cells.iter().zip(&self.placed).enumerate())
            .filter(|(i, (_, n))| **n > 0 && !self.top_ids.contains(i))
            .map(|(_, (c, n))| (c.name.as_str(), *n))
            .collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        v
    }

    /// 頂層自己標的字（接腳、線名），照字排、不重複
    pub fn labels(&self) -> Vec<String> {
        let all = self.top_ids.iter().flat_map(|&i| &self.cells[i].texts);
        let v: std::collections::BTreeSet<&str> = all.map(|t| t.2.as_str()).collect();
        v.into_iter().map(str::to_owned).collect()
    }

    /// 全圖範圍；空的版圖是 None
    pub fn bounds(&self) -> Option<Rect> {
        self.bounds
    }

    /// 視窗裡要畫的東西。`visible[i]` 是第 i 個圖層開不開，沒給到的當開。
    /// 從頂層往下走、大的先：外框跟視窗不相交的結構跳過，畫面上不到兩個像素的結構（或陣列的一段）
    /// 不再往下、照它含的圖層畫成點；長寬都不到一個像素的多邊形也畫成點，同一個像素只留一個點。
    /// 多邊形超過 20 萬個、文字超過 5000 個、或要走的太多時見 [`LayoutView::crowded`]。
    pub fn view(&self, window: Rect, px_w: u32, px_h: u32, visible: &[bool]) -> LayoutView {
        self.view_limited(window, px_w, px_h, visible, LIMITS)
    }

    fn view_limited(
        &self,
        window: Rect,
        px_w: u32,
        px_h: u32,
        visible: &[bool],
        lim: Limits,
    ) -> LayoutView {
        let w = window;
        let (pw, ph) = (px_w.max(1) as usize, px_h.max(1) as usize);
        let db_per_px = (w.width() / pw as f64).max(w.height() / ph as f64);
        let mut vis = vec![0u64; self.words];
        for i in 0..self.layers.len() {
            if visible.get(i).copied().unwrap_or(true) {
                vis[i / 64] |= 1 << (i % 64);
            }
        }
        let mut s = Walk {
            lay: self,
            px: db_per_px,
            pw,
            ph,
            vis,
            dotted: Vec::new(),
            heap: BinaryHeap::new(),
            lim,
            texts_off: false,
            v: LayoutView {
                window,
                db_per_px,
                db_in_user: self.db_in_user,
                db_in_meters: self.db_in_meters,
                points: Vec::new(),
                polygons: Vec::new(),
                dots: Vec::new(),
                texts: Vec::new(),
                crowded: false,
            },
        };
        for &t in &self.top_ids {
            if let Some(b) = self.cell_bb[t] {
                s.add(Item::new(t, Tr::ID, [0.0; 2], [0.0; 2], [0, 1], [0, 1], b));
            }
        }
        let mut work = 0;
        while let Some(mut it) = s.heap.pop() {
            work += 1;
            if work > lim.work {
                // 走不完：剩下的（都比畫過的小）照外框畫成點，整張還是看得到輪廓
                s.v.crowded = true;
                s.fold(&it);
                continue;
            }
            let (nc, nr) = (it.c[1] - it.c[0], it.r[1] - it.r[0]);
            if nc > 1 || nr > 1 {
                let spread_x = (it.bb[2] - it.bb[0]) - (it.one[2] - it.one[0]);
                let spread_y = (it.bb[3] - it.bb[1]) - (it.one[3] - it.one[1]);
                if spread_x < s.px && spread_y < s.px {
                    // 整段陣列疊在同一個像素裡（間距 0 之類）：畫一個就好
                    it = it.sub([it.c[0], it.c[0] + 1], [it.r[0], it.r[0] + 1]);
                } else {
                    // 陣列切兩半再看，只有碰到視窗的那半繼續，不用逐個試
                    let (a, b) = if nc >= nr {
                        let m = it.c[0] + nc / 2;
                        (it.sub([it.c[0], m], it.r), it.sub([m, it.c[1]], it.r))
                    } else {
                        let m = it.r[0] + nr / 2;
                        (it.sub(it.c, [it.r[0], m]), it.sub(it.c, [m, it.r[1]]))
                    };
                    s.add(a);
                    s.add(b);
                    continue;
                }
            }
            work += s.expand(&it);
        }
        s.v
    }

    /// 兩點（資料庫座標）的距離，單位是 user unit（見 [`Layout::unit`]）
    pub fn distance(&self, a: [f64; 2], b: [f64; 2]) -> f64 {
        (a[0] - b[0]).hypot(a[1] - b[1]) * self.db_in_user
    }

    /// user unit 的名字：一般是 µm（user unit = db_in_meters / db_in_user 公尺）
    pub fn unit(&self) -> &'static str {
        let m = self.db_in_meters / self.db_in_user;
        let near = |x: f64| (m / x - 1.0).abs() < 1e-6;
        if near(1e-6) {
            "µm"
        } else if near(1e-9) {
            "nm"
        } else if near(1e-3) {
            "mm"
        } else if near(1.0) {
            "m"
        } else {
            "單位"
        }
    }
}

impl Rect {
    pub fn width(&self) -> f64 {
        self.x1 - self.x0
    }

    pub fn height(&self) -> f64 {
        self.y1 - self.y0
    }

    /// 把 `bounds` 整個放進 px_w×px_h 的畫面（四邊留 5%），長寬比跟畫面一樣
    pub fn fit(bounds: Rect, px_w: u32, px_h: u32) -> Rect {
        let (pw, ph) = (f64::from(px_w.max(1)), f64::from(px_h.max(1)));
        let s = (bounds.width().max(1.0) * 1.1 / pw).max(bounds.height().max(1.0) * 1.1 / ph);
        let (cx, cy) = ((bounds.x0 + bounds.x1) / 2.0, (bounds.y0 + bounds.y1) / 2.0);
        let (hw, hh) = (s * pw / 2.0, s * ph / 2.0);
        Rect {
            x0: cx - hw,
            y0: cy - hh,
            x1: cx + hw,
            y1: cy + hh,
        }
    }

    /// 畫面像素（左上是原點、y 朝下）→ 資料庫座標
    pub fn px_to_db(&self, px_w: u32, px_h: u32, mx: f64, my: f64) -> [f64; 2] {
        [
            self.x0 + mx / f64::from(px_w.max(1)) * self.width(),
            self.y1 - my / f64::from(px_h.max(1)) * self.height(),
        ]
    }

    /// 以滑鼠 (mx, my) 像素為中心縮放，滑鼠底下那點不動；factor > 1 放大。
    /// 最小看到 1 個資料庫單位、最大 40 億（i32 全範圍）
    pub fn zoom_at(&self, px_w: u32, px_h: u32, mx: f64, my: f64, factor: f64) -> Rect {
        if !factor.is_finite() || factor <= 0.0 {
            return *self;
        }
        let (lo, hi) = (
            self.width().min(self.height()),
            self.width().max(self.height()),
        );
        let f = factor.min(lo.max(1.0)).max(hi / 4e9);
        let p = self.px_to_db(px_w, px_h, mx, my);
        let (w, h) = (self.width() / f, self.height() / f);
        let x0 = p[0] - mx / f64::from(px_w.max(1)) * w;
        let y1 = p[1] + my / f64::from(px_h.max(1)) * h;
        Rect {
            x0,
            y0: y1 - h,
            x1: x0 + w,
            y1,
        }
    }

    /// 拖曳平移：滑鼠拖了 (dx, dy) 像素（向右、向下為正），畫面跟著手走
    pub fn pan(&self, px_w: u32, px_h: u32, dx: f64, dy: f64) -> Rect {
        let sx = dx / f64::from(px_w.max(1)) * self.width();
        let sy = dy / f64::from(px_h.max(1)) * self.height();
        Rect {
            x0: self.x0 - sx,
            y0: self.y0 + sy,
            x1: self.x1 - sx,
            y1: self.y1 + sy,
        }
    }
}

/// 一個結構（cell）裡自己的東西，座標是結構自己的
#[derive(Debug, Default)]
struct Cell {
    name: String,
    points: Vec<[i32; 2]>,
    /// 讀完照大小排，大的先（view 多邊形超過上限時留下大的）
    polys: Vec<Poly>,
    texts: Vec<(u32, [i32; 2], String)>,
    refs: Vec<Ref>,
}

impl Cell {
    fn shape(&mut self, layer: u32, p: Vec<[i32; 2]>) {
        let bbox = p
            .iter()
            .fold([i32::MAX, i32::MAX, i32::MIN, i32::MIN], |b, q| {
                [
                    b[0].min(q[0]),
                    b[1].min(q[1]),
                    b[2].max(q[0]),
                    b[3].max(q[1]),
                ]
            });
        self.polys.push(Poly {
            layer,
            start: self.points.len() as u32,
            len: p.len() as u32,
            bbox,
        });
        self.points.extend(p);
    }
}

/// 參照到檔裡沒有的結構
const NONE: u32 = u32::MAX;

/// SREF（1×1）或 AREF：第 (c, r) 個擺在 tr 再平移 c*col + r*row
#[derive(Debug)]
struct Ref {
    /// 讀檔時是名字的編號，讀完換成結構的索引（沒有的是 [`NONE`]）
    cell: u32,
    tr: Tr,
    cols: u32,
    rows: u32,
    col: [f64; 2],
    row: [f64; 2],
}

/// 仿射轉換：x' = m0 x + m1 y + t0，y' = m2 x + m3 y + t1
#[derive(Debug, Clone, Copy)]
struct Tr {
    m: [f64; 4],
    t: [f64; 2],
}

impl Tr {
    const ID: Tr = Tr {
        m: [1.0, 0.0, 0.0, 1.0],
        t: [0.0, 0.0],
    };

    /// GDS 的順序：先對 x 軸鏡像、再倍率、再逆時針轉、最後平移到 at。
    // shortcut: 不管 abs_mag／abs_angle（絕對倍率、角度，幾乎沒人用），遇到真檔再加
    fn new(s: Option<&Strans>, at: [f64; 2]) -> Result<Tr, String> {
        let mag = s.and_then(|s| s.mag).map_or(1.0, f64::from);
        let ang = s.and_then(|s| s.angle).map_or(0.0, f64::from);
        if !(mag.is_finite() && mag > 0.0 && mag < 1e6 && ang.is_finite()) {
            return Err(format!(
                "結構參照的倍率或角度不對（倍率 {mag}、角度 {ang}）"
            ));
        }
        // 90 度的倍數用整數，免得 cos 90° = 6e-17 讓格點歪掉
        let (sin, cos) = match ang.rem_euclid(360.0) {
            0.0 => (0.0, 1.0),
            90.0 => (1.0, 0.0),
            180.0 => (0.0, -1.0),
            270.0 => (-1.0, 0.0),
            a => a.to_radians().sin_cos(),
        };
        let f = if s.is_some_and(|s| s.reflection) {
            -1.0
        } else {
            1.0
        };
        Ok(Tr {
            m: [mag * cos, -mag * sin * f, mag * sin, mag * cos * f],
            t: at,
        })
    }

    /// 先做 c 再做 self
    fn then(&self, c: &Tr) -> Tr {
        let a = self.m;
        let b = c.m;
        Tr {
            m: [
                a[0] * b[0] + a[1] * b[2],
                a[0] * b[1] + a[1] * b[3],
                a[2] * b[0] + a[3] * b[2],
                a[2] * b[1] + a[3] * b[3],
            ],
            t: self.apply([c.t[0], c.t[1]]),
        }
    }

    fn apply(&self, p: [f64; 2]) -> [f64; 2] {
        let m = self.m;
        [
            m[0] * p[0] + m[1] * p[1] + self.t[0],
            m[2] * p[0] + m[3] * p[1] + self.t[1],
        ]
    }

    /// 只轉不平移（陣列的間距）
    fn lin(&self, v: [f64; 2]) -> [f64; 2] {
        let m = self.m;
        [m[0] * v[0] + m[1] * v[1], m[2] * v[0] + m[3] * v[1]]
    }
}

/// 四捨五入回資料庫格點；超出 i32 回錯誤（NaN 也是）
fn grid(v: f64) -> Result<i32, String> {
    let r = v.round();
    if r >= f64::from(i32::MIN) && r <= f64::from(i32::MAX) {
        Ok(r as i32)
    } else {
        Err("展開後座標超出範圍".into())
    }
}

fn xy(v: &[I32]) -> Vec<[i32; 2]> {
    v.as_chunks::<2>()
        .0
        .iter()
        .map(|[x, y]| [x.get(), y.get()])
        .collect()
}

/// 多邊形的點：去掉跟第一點一樣的收尾點，不到 3 點的不收
fn closed(mut p: Vec<[i32; 2]>) -> Option<Vec<[i32; 2]>> {
    if p.len() > 1 && p.first() == p.last() {
        p.pop();
    }
    (p.len() >= 3).then_some(p)
}

/// PATH 照寬度變成一段一段的四邊形。端點照 pathtype 延伸：0 不延伸、2 延伸半寬、4 照 bgn／end_extn；
/// 中間的轉角兩段都延伸半寬，直角轉彎剛好補滿。
// shortcut: 圓頭（pathtype 1）當方頭、斜角轉彎外側會多出一點、負寬（不跟著倍率）當正寬；要精確外框再改成算整條的外框
fn path_quads(
    p: &[[i32; 2]],
    width: i32,
    pathtype: i16,
    bgn: i32,
    end: i32,
) -> Result<Vec<Vec<[i32; 2]>>, String> {
    let hw = f64::from(width).abs() / 2.0;
    let (e0, e1) = match pathtype {
        1 | 2 => (hw, hw),
        4 => (f64::from(bgn), f64::from(end)),
        _ => (0.0, 0.0),
    };
    let segs = p.len().saturating_sub(1);
    let mut out = Vec::with_capacity(segs);
    for i in 0..segs {
        let (a, b) = (p[i].map(f64::from), p[i + 1].map(f64::from));
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l = dx.hypot(dy);
        if l == 0.0 {
            continue;
        }
        let (ux, uy) = (dx / l, dy / l);
        let s = if i == 0 { e0 } else { hw };
        let t = if i + 1 == segs { e1 } else { hw };
        let (a, b) = (
            [a[0] - ux * s, a[1] - uy * s],
            [b[0] + ux * t, b[1] + uy * t],
        );
        let (nx, ny) = (-uy * hw, ux * hw);
        let q = [
            [a[0] + nx, a[1] + ny],
            [b[0] + nx, b[1] + ny],
            [b[0] - nx, b[1] - ny],
            [a[0] - nx, a[1] - ny],
        ];
        out.push(
            q.iter()
                .map(|c| Ok([grid(c[0])?, grid(c[1])?]))
                .collect::<Result<_, String>>()?,
        );
    }
    Ok(out)
}

/// 讀檔時存了多少（檔裡實際有的，不是攤平後的）；超過上限的不存、記 truncated
#[derive(Default)]
struct Room {
    max_shapes: usize,
    shapes: usize,
    points: usize,
    text_bytes: usize,
    refs: usize,
    truncated: bool,
}

impl Room {
    fn ok(&mut self, ok: bool) -> bool {
        self.truncated |= !ok;
        ok
    }

    fn shape(&mut self, points: usize) -> bool {
        let ok = self.shapes < self.max_shapes && self.points + points <= MAX_POINTS;
        if ok {
            self.shapes += 1;
            self.points += points;
        }
        self.ok(ok)
    }

    fn text(&mut self, bytes: usize) -> bool {
        let ok = self.shapes < self.max_shapes && self.text_bytes + bytes <= MAX_TEXT_BYTES;
        if ok {
            self.shapes += 1;
            self.text_bytes += bytes;
        }
        self.ok(ok)
    }

    fn reference(&mut self) -> bool {
        let ok = self.refs < MAX_REFS;
        self.refs += usize::from(ok);
        self.ok(ok)
    }
}

fn parse_limited(bytes: &[u8], max_shapes: usize) -> Result<Layout, String> {
    let mut lib_name = String::new();
    let mut units = None;
    let mut cells: Vec<Cell> = Vec::new();
    let mut cur: Option<Cell> = None;
    let mut room = Room {
        max_shapes,
        ..Room::default()
    };
    let mut keys: HashMap<(i16, i16), u32> = HashMap::new();
    let mut layer_keys: Vec<(i16, i16)> = Vec::new();
    // 超過上限的圖層先都記成最後一個，讀完整檔回錯誤
    let mut too_many_layers = false;
    let mut layer_of = |k: (i16, i16), over: &mut bool| {
        if let Some(&i) = keys.get(&k) {
            return i;
        }
        if layer_keys.len() >= MAX_LAYERS {
            *over = true;
            return MAX_LAYERS as u32 - 1;
        }
        layer_keys.push(k);
        keys.insert(k, layer_keys.len() as u32 - 1);
        layer_keys.len() as u32 - 1
    };
    // 參照的名字只存一份（大檔幾百萬個參照大多指同幾個標準元件）
    let mut names: HashMap<String, u32> = HashMap::new();
    let mut name_list: Vec<String> = Vec::new();
    let mut name_id = |n: &str| {
        let n = n.trim_end_matches('\0');
        if let Some(&i) = names.get(n) {
            return i;
        }
        name_list.push(n.to_owned());
        names.insert(n.to_owned(), name_list.len() as u32 - 1);
        name_list.len() as u32 - 1
    };
    let mut ended = false;
    for ev in GdsParser::new(bytes) {
        match ev.map_err(|e| format!("GDS 檔讀不懂（壞檔或被截斷）：{e}"))? {
            GdsEvent::LibraryBegin(l) => {
                lib_name = l.lib_name.trim_end_matches('\0').to_owned();
                units = Some((l.db_in_user, l.db_in_meters));
            }
            GdsEvent::StructureBegin(s) => {
                cur = Some(Cell {
                    name: s.name.trim_end_matches('\0').to_owned(),
                    ..Cell::default()
                })
            }
            GdsEvent::StructureEnd => {
                if cells.len() >= MAX_CELLS {
                    return Err(format!("GDS 檔的結構超過 {MAX_CELLS} 個"));
                }
                cells.push(cur.take().ok_or("GDS 檔的結構沒有開頭")?);
            }
            GdsEvent::LibraryEnd => ended = true,
            GdsEvent::Property(_) => {}
            GdsEvent::Element(e) => {
                let c = cur.as_mut().ok_or("GDS 檔的元素不在結構裡")?;
                match e {
                    Element::Boundary(b) => {
                        if let Some(p) = closed(xy(&b.xy)) {
                            if room.shape(p.len()) {
                                c.shape(layer_of((b.layer, b.datatype), &mut too_many_layers), p);
                            }
                        }
                    }
                    Element::Box(b) => {
                        if let Some(p) = closed(xy(&b.xy)) {
                            if room.shape(p.len()) {
                                c.shape(layer_of((b.layer, b.boxtype), &mut too_many_layers), p);
                            }
                        }
                    }
                    Element::Path(p) => {
                        let quads = path_quads(
                            &xy(&p.xy),
                            p.width.unwrap_or(0),
                            p.pathtype.unwrap_or(0),
                            p.bgn_extn.unwrap_or(0),
                            p.end_extn.unwrap_or(0),
                        )?;
                        for q in quads {
                            if room.shape(q.len()) {
                                c.shape(layer_of((p.layer, p.datatype), &mut too_many_layers), q);
                            }
                        }
                    }
                    Element::Text(t) => {
                        let at = *xy(&t.xy).first().ok_or("GDS 的 TEXT 沒有位置")?;
                        let text = t.string.trim_end_matches('\0');
                        let text = match text.char_indices().nth(MAX_TEXT_CHARS) {
                            Some((i, _)) => format!("{}…", &text[..i]),
                            None => text.to_owned(),
                        };
                        if room.text(text.len()) {
                            c.texts.push((
                                layer_of((t.layer, t.texttype), &mut too_many_layers),
                                at,
                                text,
                            ));
                        }
                    }
                    Element::Sref(s) => {
                        let at = *xy(&s.xy).first().ok_or("GDS 的 SREF 沒有位置")?;
                        let tr = Tr::new(s.strans.as_ref(), at.map(f64::from))?;
                        if room.reference() {
                            c.refs.push(Ref {
                                cell: name_id(s.sname),
                                tr,
                                cols: 1,
                                rows: 1,
                                col: [0.0; 2],
                                row: [0.0; 2],
                            });
                        }
                    }
                    Element::Aref(a) => {
                        let p = xy(&a.xy);
                        let (cols, rows) = a.colrow;
                        if p.len() < 3 || cols < 1 || rows < 1 {
                            return Err(format!(
                                "GDS 的 AREF 不對（{cols}×{rows}、{} 點）",
                                p.len()
                            ));
                        }
                        let [o, ce, re] = [p[0], p[1], p[2]].map(|q| q.map(f64::from));
                        let (cols, rows) = (cols as u32, rows as u32);
                        let step = |e: [f64; 2], n: u32| {
                            [(e[0] - o[0]) / f64::from(n), (e[1] - o[1]) / f64::from(n)]
                        };
                        let tr = Tr::new(a.strans.as_ref(), o)?;
                        if room.reference() {
                            c.refs.push(Ref {
                                cell: name_id(a.sname),
                                tr,
                                cols,
                                rows,
                                col: step(ce, cols),
                                row: step(re, rows),
                            });
                        }
                    }
                    Element::Node(_) => {}
                }
            }
        }
    }
    if !ended || cur.is_some() {
        return Err("GDS 檔不完整（沒有結尾），可能被截斷".into());
    }
    if too_many_layers {
        return Err(format!("GDS 檔的圖層超過 {MAX_LAYERS} 種"));
    }
    let (db_in_user, db_in_meters) = units.ok_or("GDS 檔沒有單位")?;
    if !(db_in_user.is_finite()
        && db_in_user > 0.0
        && db_in_meters.is_finite()
        && db_in_meters > 0.0)
    {
        return Err(format!("GDS 檔的單位不對（{db_in_user}、{db_in_meters}）"));
    }

    // 參照對上結構，沒被參照的是頂層
    let mut by_name = HashMap::new();
    for (i, c) in cells.iter().enumerate() {
        if by_name.insert(c.name.as_str(), i as u32).is_some() {
            return Err(format!("GDS 檔有兩個結構都叫 {}", c.name));
        }
    }
    // shortcut: 參照到檔裡沒有的結構就略過（KLayout 會畫成空殼），要提示再加
    let ids: Vec<u32> = (name_list.iter())
        .map(|n| by_name.get(n.as_str()).copied().unwrap_or(NONE))
        .collect();
    drop(by_name);
    let n = cells.len();
    let mut referenced = vec![false; n];
    for c in &mut cells {
        for r in &mut c.refs {
            r.cell = ids[r.cell as usize];
            if r.cell != NONE {
                referenced[r.cell as usize] = true;
            }
        }
    }
    let tops: Vec<usize> = (0..n).filter(|&i| !referenced[i]).collect();
    if tops.is_empty() && n > 0 {
        return Err("GDS 檔找不到頂層結構：結構循環參照".into());
    }

    // 圖層照 (layer, datatype) 排，索引換成排好的
    let mut order: Vec<usize> = (0..layer_keys.len()).collect();
    order.sort_by_key(|&i| layer_keys[i]);
    let mut rank = vec![0u32; order.len()];
    let mut layers: Vec<LayerInfo> = order
        .iter()
        .enumerate()
        .map(|(r, &i)| {
            rank[i] = r as u32;
            LayerInfo {
                layer: layer_keys[i].0,
                datatype: layer_keys[i].1,
                polygons: 0,
                texts: 0,
            }
        })
        .collect();
    for c in &mut cells {
        for p in &mut c.polys {
            p.layer = rank[p.layer as usize];
        }
        for t in &mut c.texts {
            t.0 = rank[t.0 as usize];
        }
        let size = |b: [i32; 4]| {
            (i64::from(b[2]) - i64::from(b[0])).max(i64::from(b[3]) - i64::from(b[1]))
        };
        c.polys.sort_by_key(|p| std::cmp::Reverse(size(p.bbox)));
    }

    let words = layers.len().div_ceil(64);
    let mut h = Hier {
        cells: &cells,
        state: vec![0; n],
        height: vec![0; n],
        bb: vec![None; n],
        has: vec![0; n * words],
        words,
        order: Vec::with_capacity(n),
    };
    for i in tops.iter().copied().chain(0..n) {
        if h.state[i] == 0 {
            h.visit(i, 0)?;
        }
    }
    let Hier {
        bb: cell_bb,
        has,
        order,
        ..
    } = h;

    // 展開後每層幾個：每個結構總共被擺幾次（上層先算），乘上自己有的
    let mut mult = vec![0u64; n];
    for &t in &tops {
        mult[t] = 1;
    }
    for &ci in order.iter().rev() {
        let m = mult[ci];
        for r in cells[ci].refs.iter().filter(|r| r.cell != NONE) {
            let k = r.cell as usize;
            let times = u64::from(r.cols) * u64::from(r.rows);
            mult[k] = mult[k].saturating_add(m.saturating_mul(times));
        }
        let m = usize::try_from(m).unwrap_or(usize::MAX);
        for p in &cells[ci].polys {
            let l = &mut layers[p.layer as usize];
            l.polygons = l.polygons.saturating_add(m);
        }
        for t in &cells[ci].texts {
            let l = &mut layers[t.0 as usize];
            l.texts = l.texts.saturating_add(m);
        }
    }

    let mut bb = None;
    for &t in &tops {
        if let Some(b) = cell_bb[t] {
            bb = Some(union(bb, b));
        }
    }
    let bounds = bb.map(|[x0, y0, x1, y1]| Rect { x0, y0, x1, y1 });
    Ok(Layout {
        lib_name,
        tops: tops.iter().map(|&i| cells[i].name.clone()).collect(),
        db_in_user,
        db_in_meters,
        truncated: room.truncated,
        layers,
        cells,
        top_ids: tops,
        cell_bb,
        has,
        words,
        bounds,
        placed: mult,
    })
}

fn in_range(v: f64) -> bool {
    v.is_finite() && v >= f64::from(i32::MIN) && v <= f64::from(i32::MAX)
}

fn union(a: Option<[f64; 4]>, b: [f64; 4]) -> [f64; 4] {
    match a {
        None => b,
        Some(a) => [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ],
    }
}

/// 外框 b 轉過去之後的外框（轉 90 度的倍數剛好，其他角度會大一點）
fn tbox(t: &Tr, b: [f64; 4]) -> [f64; 4] {
    let mut o = None;
    for p in [[b[0], b[1]], [b[2], b[1]], [b[0], b[3]], [b[2], b[3]]] {
        let q = t.apply(p);
        o = Some(union(o, [q[0], q[1], q[0], q[1]]));
    }
    o.unwrap_or(b)
}

/// 陣列第 c0..c1 行、r0..r1 列全部的外框：一個的外框 `one` 平移到四個角那幾個（間距是線性的，四角就夠）
fn grid_bb(one: [f64; 4], du: [f64; 2], dv: [f64; 2], c: [u32; 2], r: [u32; 2]) -> [f64; 4] {
    let (ca, cb) = (f64::from(c[0]), f64::from(c[1] - 1));
    let (ra, rb) = (f64::from(r[0]), f64::from(r[1] - 1));
    let mut o = None;
    for (i, j) in [(ca, ra), (cb, ra), (ca, rb), (cb, rb)] {
        let (dx, dy) = (i * du[0] + j * dv[0], i * du[1] + j * dv[1]);
        o = Some(union(
            o,
            [one[0] + dx, one[1] + dy, one[2] + dx, one[3] + dy],
        ));
    }
    o.unwrap_or(one)
}

/// 讀完算每個結構含子結構的外框、有哪些圖層；順便擋循環參照和太多層
struct Hier<'a> {
    cells: &'a [Cell],
    /// 0 沒看過、1 正在看（在這一串上，碰到就是循環）、2 看完
    state: Vec<u8>,
    /// 底下還有幾層（自己算一層）
    height: Vec<usize>,
    bb: Vec<Option<[f64; 4]>>,
    has: Vec<u64>,
    words: usize,
    /// 看完的順序：子結構一定在上層前面
    order: Vec<usize>,
}

impl Hier<'_> {
    fn visit(&mut self, ci: usize, depth: usize) -> Result<(), String> {
        let deep = || format!("GDS 檔的結構參照超過 {MAX_DEPTH} 層");
        if depth > MAX_DEPTH {
            return Err(deep());
        }
        self.state[ci] = 1;
        let cells = self.cells;
        let cell = &cells[ci];
        let w = self.words;
        let mut bb = None;
        for p in &cell.polys {
            bb = Some(union(bb, p.bbox.map(f64::from)));
            self.has[ci * w + p.layer as usize / 64] |= 1 << (p.layer % 64);
        }
        for (l, at, _) in &cell.texts {
            let [x, y] = at.map(f64::from);
            bb = Some(union(bb, [x, y, x, y]));
            self.has[ci * w + *l as usize / 64] |= 1 << (l % 64);
        }
        let mut height = 0;
        for r in cell.refs.iter().filter(|r| r.cell != NONE) {
            let k = r.cell as usize;
            match self.state[k] {
                1 => {
                    return Err(format!(
                        "GDS 檔的結構循環參照（{} → {}）",
                        cell.name, cells[k].name
                    ))
                }
                0 => self.visit(k, depth + 1)?,
                _ => {}
            }
            height = height.max(self.height[k]);
            if let Some(cb) = self.bb[k] {
                let one = tbox(&r.tr, cb);
                bb = Some(union(
                    bb,
                    grid_bb(one, r.col, r.row, [0, r.cols], [0, r.rows]),
                ));
            }
            for i in 0..w {
                self.has[ci * w + i] |= self.has[k * w + i];
            }
        }
        // 每個結構都核（不只頂層）：上層拿到的子結構外框一定在範圍裡，轉換不會算出無限大
        if bb.is_some_and(|b| !b.iter().all(|&v| in_range(v))) {
            return Err("展開後座標超出範圍".into());
        }
        self.height[ci] = height + 1;
        if height > MAX_DEPTH {
            return Err(deep());
        }
        self.bb[ci] = bb;
        self.state[ci] = 2;
        self.order.push(ci);
        Ok(())
    }
}

/// 畫面上小於幾個像素的結構不再往下走
const CELL_PX: f64 = 2.0;

/// view 走階層時的一件事：結構 `cell` 照 `base` 擺、再平移 c*du + r*dv，c、r 是陣列的一段（SREF、頂層是 1×1）
#[derive(Clone, Copy)]
struct Item {
    cell: usize,
    base: Tr,
    du: [f64; 2],
    dv: [f64; 2],
    c: [u32; 2],
    r: [u32; 2],
    /// (c0, r0) 那一個的外框
    one: [f64; 4],
    /// 整段的外框
    bb: [f64; 4],
}

impl Item {
    fn new(
        cell: usize,
        base: Tr,
        du: [f64; 2],
        dv: [f64; 2],
        c: [u32; 2],
        r: [u32; 2],
        cb: [f64; 4],
    ) -> Item {
        let one = tbox(&base, cb);
        let (oc, or) = (f64::from(c[0]), f64::from(r[0]));
        let one = [
            one[0] + oc * du[0] + or * dv[0],
            one[1] + oc * du[1] + or * dv[1],
            one[2] + oc * du[0] + or * dv[0],
            one[3] + oc * du[1] + or * dv[1],
        ];
        let mut it = Item {
            cell,
            base,
            du,
            dv,
            c,
            r,
            one,
            bb: one,
        };
        it.bb = grid_bb(one, du, dv, [0, c[1] - c[0]], [0, r[1] - r[0]]);
        it
    }

    /// 同一個陣列的另一段
    fn sub(&self, c: [u32; 2], r: [u32; 2]) -> Item {
        let (dc, dr) = (
            f64::from(c[0]) - f64::from(self.c[0]),
            f64::from(r[0]) - f64::from(self.r[0]),
        );
        let (dx, dy) = (
            dc * self.du[0] + dr * self.dv[0],
            dc * self.du[1] + dr * self.dv[1],
        );
        let o = self.one;
        let one = [o[0] + dx, o[1] + dy, o[2] + dx, o[3] + dy];
        Item {
            c,
            r,
            one,
            bb: grid_bb(one, self.du, self.dv, [0, c[1] - c[0]], [0, r[1] - r[0]]),
            ..*self
        }
    }

    fn size(&self) -> f64 {
        (self.bb[2] - self.bb[0]).max(self.bb[3] - self.bb[1])
    }
}

// BinaryHeap 照外框大小排，大的先拿
impl PartialEq for Item {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o).is_eq()
    }
}
impl Eq for Item {}
impl PartialOrd for Item {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Item {
    fn cmp(&self, o: &Self) -> Ordering {
        self.size().total_cmp(&o.size())
    }
}

/// 一次 view 走階層的過程
struct Walk<'a> {
    lay: &'a Layout,
    px: f64,
    pw: usize,
    ph: usize,
    /// 開著的圖層（位元）
    vis: Vec<u64>,
    /// 每個像素的點是 v.dots 的第幾個（u32::MAX 是還沒有；用到才配），比 HashMap 快很多。
    /// 每層各留一個點的話，整顆晶片全圖會有 800 萬個點（TT02：39 層），畫面畫不動
    dotted: Vec<u32>,
    heap: BinaryHeap<Item>,
    lim: Limits,
    texts_off: bool,
    v: LayoutView,
}

impl Walk<'_> {
    fn on(&self, l: u32) -> bool {
        self.vis[l as usize / 64] >> (l % 64) & 1 == 1
    }

    fn hits(&self, b: &[f64; 4]) -> bool {
        let w = &self.v.window;
        !(b[2] < w.x0 || b[0] > w.x1 || b[3] < w.y0 || b[1] > w.y1)
    }

    /// 碰到視窗、有開著的圖層才看；太小的直接畫成點，其他排進去
    fn add(&mut self, it: Item) {
        let lay = self.lay;
        let has = &lay.has[it.cell * lay.words..][..lay.words];
        if !self.hits(&it.bb) || !has.iter().zip(&self.vis).any(|(a, b)| a & b != 0) {
            return;
        }
        let tiny =
            it.bb[2] - it.bb[0] < CELL_PX * self.px && it.bb[3] - it.bb[1] < CELL_PX * self.px;
        let cell = &lay.cells[it.cell];
        // 只有文字的結構（外框是一點）擺一個的照樣走進去，不然字永遠出不來
        let text_only = cell.polys.is_empty() && cell.refs.is_empty();
        let single = it.c[1] - it.c[0] == 1 && it.r[1] - it.r[0] == 1;
        let full = self.heap.len() >= self.lim.heap;
        self.v.crowded |= full && !tiny;
        if (tiny && !(text_only && single)) || full {
            self.fold(&it);
        } else {
            self.heap.push(it);
        }
    }

    /// 不往下走：在外框中心，照它含的開著的圖層各畫一個點
    fn fold(&mut self, it: &Item) {
        let lay = self.lay;
        let has = &lay.has[it.cell * lay.words..][..lay.words];
        let (cx, cy) = ((it.bb[0] + it.bb[2]) / 2.0, (it.bb[1] + it.bb[3]) / 2.0);
        for (i, &a) in has.iter().enumerate() {
            let mut bits = a & self.vis[i];
            while bits != 0 {
                self.dot(i * 64 + bits.trailing_zeros() as usize, cx, cy);
                bits &= bits - 1;
            }
        }
    }

    fn dot(&mut self, layer: usize, cx: f64, cy: f64) {
        let (w, pw, ph) = (self.v.window, self.pw, self.ph);
        // 負的 as usize 變 0；外框只碰到視窗邊的會算到邊上的像素
        let px = (((cx - w.x0) / self.px) as usize).min(pw - 1);
        let py = (((cy - w.y0) / self.px) as usize).min(ph - 1);
        if self.dotted.is_empty() {
            self.dotted = vec![u32::MAX; pw * ph];
        }
        let d = ViewDot {
            layer,
            at: [cx.round() as i32, cy.round() as i32],
        };
        let k = &mut self.dotted[py * pw + px];
        match self.v.dots.get_mut(*k as usize) {
            Some(old) if old.layer < layer => *old = d,
            Some(_) => {}
            None => {
                *k = self.v.dots.len() as u32;
                self.v.dots.push(d);
            }
        }
    }

    /// 擺一個的結構：畫自己的多邊形、文字，子結構排進去；回做了幾件事
    fn expand(&mut self, it: &Item) -> usize {
        let lay = self.lay;
        let cell = &lay.cells[it.cell];
        let (c, r) = (f64::from(it.c[0]), f64::from(it.r[0]));
        let t = Tr {
            m: it.base.m,
            t: [
                it.base.t[0] + c * it.du[0] + r * it.dv[0],
                it.base.t[1] + c * it.du[1] + r * it.dv[1],
            ],
        };
        // 外框都在 i32 裡（讀檔時核過），as 不會溢位
        let grid = |p: [f64; 2]| [p[0].round() as i32, p[1].round() as i32];
        for p in &cell.polys {
            if !self.on(p.layer) {
                continue;
            }
            let b = tbox(&t, p.bbox.map(f64::from));
            if !self.hits(&b) {
                continue;
            }
            let tiny = b[2] - b[0] < self.px && b[3] - b[1] < self.px;
            let full = self.v.polygons.len() >= self.lim.polys
                || self.v.points.len() + p.len as usize > self.lim.points;
            if tiny || full {
                self.v.crowded |= !tiny;
                self.dot(p.layer as usize, (b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
                continue;
            }
            let (s, n) = (p.start as usize, p.len as usize);
            self.v.polygons.push(ViewPolygon {
                layer: p.layer as usize,
                start: self.v.points.len(),
                len: n,
            });
            (self.v.points).extend(
                cell.points[s..s + n]
                    .iter()
                    .map(|q| grid(t.apply(q.map(f64::from)))),
            );
        }
        if !self.texts_off {
            for (l, at, text) in &cell.texts {
                let q = t.apply(at.map(f64::from));
                if !self.on(*l) || !self.hits(&[q[0], q[1], q[0], q[1]]) {
                    continue;
                }
                if self.v.texts.len() >= self.lim.texts {
                    self.v.texts.clear();
                    self.v.crowded = true;
                    self.texts_off = true;
                    break;
                }
                self.v.texts.push(ViewText {
                    layer: *l as usize,
                    at: grid(q),
                    text: text.clone(),
                });
            }
        }
        for rf in &cell.refs {
            let Some(&Some(cb)) = lay.cell_bb.get(rf.cell as usize) else {
                continue;
            };
            let base = t.then(&rf.tr);
            let (du, dv) = (t.lin(rf.col), t.lin(rf.row));
            self.add(Item::new(
                rf.cell as usize,
                base,
                du,
                dv,
                [0, rf.cols],
                [0, rf.rows],
                cb,
            ));
        }
        cell.polys.len() + cell.texts.len() + cell.refs.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gdsii::parser::{
        Aref, Boundary, GdsBox, LibraryBegin, Path as GPath, Sref, StructureBegin, Text, XyCoords,
    };
    use gdsii::{GdsEightByteReal, I16};

    fn c(v: &[i32]) -> XyCoords<'static> {
        v.iter().map(|&x| I32::new(x)).collect::<Vec<_>>().into()
    }

    fn rect(layer: i16, x0: i32, y0: i32, x1: i32, y1: i32) -> Element<'static> {
        Element::Boundary(Boundary {
            elflags: None,
            plex: None,
            layer,
            datatype: 0,
            xy: c(&[x0, y0, x1, y0, x1, y1, x0, y1, x0, y0]),
        })
    }

    fn strans(reflection: bool, mag: f64, angle: f64) -> Option<Strans> {
        Some(Strans {
            reflection,
            abs_mag: false,
            abs_angle: false,
            mag: Some(GdsEightByteReal::try_from(mag).unwrap()),
            angle: Some(GdsEightByteReal::try_from(angle).unwrap()),
        })
    }

    fn sref(name: &'static str, x: i32, y: i32, st: Option<Strans>) -> Element<'static> {
        Element::Sref(Sref {
            elflags: None,
            plex: None,
            sname: name,
            strans: st,
            xy: c(&[x, y]),
        })
    }

    fn aref(name: &'static str, cols: i16, rows: i16, xy: &[i32]) -> Element<'static> {
        Element::Aref(Aref {
            elflags: None,
            plex: None,
            sname: name,
            strans: None,
            colrow: (cols, rows),
            xy: c(xy),
        })
    }

    /// 單位 1nm、user unit 1µm 的 GDS
    fn gds(cells: Vec<(&'static str, Vec<Element<'static>>)>) -> Vec<u8> {
        let ts = [I16::new(0); 12];
        let mut ev = vec![GdsEvent::LibraryBegin(LibraryBegin {
            version: 5,
            timestamps: &ts,
            lib_name: "LIB",
            db_in_user: 0.001,
            db_in_meters: 1e-9,
            reflibs: None,
            fonts: None,
            attrtable: None,
            generations: None,
        })];
        for (name, els) in cells {
            ev.push(GdsEvent::StructureBegin(StructureBegin {
                timestamps: &ts,
                name,
            }));
            ev.extend(els.into_iter().map(GdsEvent::Element));
            ev.push(GdsEvent::StructureEnd);
        }
        ev.push(GdsEvent::LibraryEnd);
        let mut out = Vec::new();
        gdsii::writer::write_all(&mut out, ev).unwrap();
        out
    }

    /// 放很大看全圖（不會合成點）
    fn flat(l: &Layout) -> LayoutView {
        let b = l.bounds().unwrap();
        let w = Rect {
            x0: b.x0 - 1.0,
            y0: b.y0 - 1.0,
            x1: b.x1 + 1.0,
            y1: b.y1 + 1.0,
        };
        let v = l.view(w, 1 << 20, 1 << 20, &[]);
        assert!(v.dots.is_empty() && !v.crowded);
        v
    }

    /// 全圖每個多邊形的外框，排好
    fn bboxes(l: &Layout) -> Vec<[i32; 4]> {
        let v = flat(l);
        let mut out: Vec<_> = (v.polygons.iter())
            .map(|p| {
                let pts = &v.points[p.start..p.start + p.len];
                pts.iter()
                    .fold([i32::MAX, i32::MAX, i32::MIN, i32::MIN], |b, q| {
                        [
                            b[0].min(q[0]),
                            b[1].min(q[1]),
                            b[2].max(q[0]),
                            b[3].max(q[1]),
                        ]
                    })
            })
            .collect();
        out.sort();
        out
    }

    #[test]
    fn 圖層_四種元素都讀得出來() {
        let path = Element::Path(GPath {
            elflags: None,
            plex: None,
            layer: 1,
            datatype: 3,
            pathtype: Some(0),
            width: Some(10),
            bgn_extn: None,
            end_extn: None,
            xy: c(&[0, 0, 100, 0, 100, 100]),
        });
        let bx = Element::Box(GdsBox {
            elflags: None,
            plex: None,
            layer: 2,
            boxtype: 0,
            xy: c(&[0, 0, 5, 0, 5, 5, 0, 5, 0, 0]),
        });
        let text = Element::Text(Text {
            elflags: None,
            plex: None,
            layer: 5,
            texttype: 0,
            presentation: None,
            pathtype: None,
            width: None,
            strans: None,
            xy: c(&[7, 8]),
            string: "VDD",
        });
        let l = Layout::parse(&gds(vec![(
            "TOP",
            vec![rect(1, 0, 0, 10, 10), path, bx, text],
        )]))
        .unwrap();
        assert_eq!(l.lib_name, "LIB");
        assert_eq!(l.tops, ["TOP"]);
        let got: Vec<_> = l
            .layers()
            .iter()
            .map(|i| (i.layer, i.datatype, i.polygons, i.texts))
            .collect();
        assert_eq!(
            got,
            [(1, 0, 1, 0), (1, 3, 2, 0), (2, 0, 1, 0), (5, 0, 0, 1)]
        );
        // PATH 兩段：第一段起點不延伸、轉角延伸半寬；第二段轉角延伸、終點不延伸
        assert_eq!(
            bboxes(&l),
            [
                [0, -5, 105, 5],
                [0, 0, 5, 5],
                [0, 0, 10, 10],
                [95, -5, 105, 100]
            ]
        );
        assert_eq!(
            l.bounds(),
            Some(Rect {
                x0: 0.0,
                y0: -5.0,
                x1: 105.0,
                y1: 100.0
            })
        );
        let v = l.view(l.bounds().unwrap(), 100, 100, &[]);
        assert_eq!(
            v.texts,
            [ViewText {
                layer: 3,
                at: [7, 8],
                text: "VDD".into()
            }]
        );
        assert_eq!(v.polygons[0].len, 4, "收尾點不重複");
    }

    #[test]
    fn sref_平移旋轉鏡像倍率() {
        let child = || ("C", vec![rect(1, 0, 0, 10, 20)]);
        // 鏡像 (x,-y) → 逆時針 90° (-y,x) → +(100,0)：(10,20)→(10,-20)→(20,10)→(120,10)
        let l = Layout::parse(&gds(vec![
            child(),
            ("T", vec![sref("C", 100, 0, strans(true, 1.0, 90.0))]),
        ]))
        .unwrap();
        assert_eq!(l.tops, ["T"]);
        assert_eq!(bboxes(&l), [[100, 0, 120, 10]]);
        assert_eq!(flat(&l).points, [[100, 0], [100, 10], [120, 10], [120, 0]]);
        let l = Layout::parse(&gds(vec![
            child(),
            ("T", vec![sref("C", 0, 0, strans(false, 2.0, 180.0))]),
        ]))
        .unwrap();
        assert_eq!(bboxes(&l), [[-20, -40, 0, 0]]);
        // 兩層：外層平移 (1000,0)、內層轉 90°
        let mid = ("M", vec![sref("C", 0, 0, strans(false, 1.0, 90.0))]);
        let l = Layout::parse(&gds(vec![
            child(),
            mid,
            ("T", vec![sref("M", 1000, 0, None)]),
        ]))
        .unwrap();
        assert_eq!(bboxes(&l), [[980, 0, 1000, 10]]);
    }

    #[test]
    fn aref_展開數量和位置() {
        let l = Layout::parse(&gds(vec![
            ("C", vec![rect(1, 0, 0, 10, 10)]),
            ("T", vec![aref("C", 3, 2, &[0, 0, 300, 0, 0, 200])]),
        ]))
        .unwrap();
        assert_eq!(l.layers()[0].polygons, 6);
        assert!(bboxes(&l).contains(&[200, 100, 210, 110]));
        assert!(!l.truncated);
    }

    #[test]
    fn 視窗裁切_關掉的圖層不給() {
        let l = Layout::parse(&gds(vec![(
            "T",
            vec![
                rect(1, 0, 0, 100, 100),
                rect(1, 5000, 5000, 5100, 5100),
                rect(2, 0, 0, 50, 50),
            ],
        )]))
        .unwrap();
        let w = Rect {
            x0: -10.0,
            y0: -10.0,
            x1: 200.0,
            y1: 200.0,
        };
        let v = l.view(w, 210, 210, &[]);
        assert_eq!(v.polygons.len(), 2);
        let v = l.view(w, 210, 210, &[true, false]);
        assert_eq!(
            v.polygons,
            [ViewPolygon {
                layer: 0,
                start: 0,
                len: 4
            }]
        );
        assert_eq!(v.points, [[0, 0], [100, 0], [100, 100], [0, 100]]);
        assert!((v.db_in_user - 0.001).abs() < 1e-15 && (v.db_in_meters - 1e-9).abs() < 1e-21);
    }

    #[test]
    fn 比像素小的多邊形合成一個點() {
        // 100 個 1×1 擠在 20×20 裡，一個像素 100 單位 → 同一個像素一個點；大的照畫
        let mut els: Vec<_> = (0..100)
            .map(|i| {
                rect(
                    1,
                    (i % 10) * 2,
                    (i / 10) * 2,
                    (i % 10) * 2 + 1,
                    (i / 10) * 2 + 1,
                )
            })
            .collect();
        els.push(rect(1, 0, 0, 5000, 5000));
        els.push(rect(2, 9000, 9000, 9001, 9001));
        let l = Layout::parse(&gds(vec![("T", els)])).unwrap();
        let v = l.view(
            Rect {
                x0: 0.0,
                y0: 0.0,
                x1: 10000.0,
                y1: 10000.0,
            },
            100,
            100,
            &[],
        );
        assert_eq!(v.db_per_px, 100.0);
        assert_eq!(v.polygons.len(), 1);
        assert_eq!(v.dots.len(), 2);
        assert!(!v.crowded);
        assert_eq!(
            v.dots[1],
            ViewDot {
                layer: 1,
                at: [9001, 9001]
            }
        );
    }

    #[test]
    fn 視窗東西太多_多的多邊形當點_文字不給() {
        let text = |x: i32| {
            Element::Text(Text {
                elflags: None,
                plex: None,
                layer: 9,
                texttype: 0,
                presentation: None,
                pathtype: None,
                width: None,
                strans: None,
                xy: c(&[x, 0]),
                string: "A",
            })
        };
        let mut els: Vec<_> = (0..5)
            .map(|i| rect(1, i * 1000, 0, i * 1000 + 500, 500))
            .collect();
        els.extend((0..3).map(|i| text(i * 1000)));
        let l = Layout::parse(&gds(vec![("T", els)])).unwrap();
        let w = Rect::fit(l.bounds().unwrap(), 100, 100);
        let v = l.view(w, 100, 100, &[]);
        assert_eq!(
            (v.polygons.len(), v.dots.len(), v.texts.len(), v.crowded),
            (5, 0, 3, false)
        );
        let lim = Limits {
            polys: 2,
            texts: 2,
            ..LIMITS
        };
        let v = l.view_limited(w, 100, 100, &[], lim);
        assert_eq!(
            (v.polygons.len(), v.dots.len(), v.texts.len(), v.crowded),
            (2, 3, 0, true)
        );
    }

    #[test]
    fn 循環參照回錯誤() {
        let e = Layout::parse(&gds(vec![
            ("A", vec![sref("B", 0, 0, None)]),
            ("B", vec![sref("A", 0, 0, None)]),
            ("T", vec![sref("A", 0, 0, None)]),
        ]))
        .unwrap_err();
        assert!(e.contains("循環"), "{e}");
        let e = Layout::parse(&gds(vec![
            ("A", vec![sref("B", 0, 0, None)]),
            ("B", vec![sref("A", 0, 0, None)]),
        ]))
        .unwrap_err();
        assert!(e.contains("循環"), "{e}");
        let e = Layout::parse(&gds(vec![
            ("T", vec![sref("A", 0, 0, None)]),
            ("A", vec![rect(1, 0, 0, 1, 1), sref("A", 5, 5, None)]),
        ]))
        .unwrap_err();
        assert!(e.contains("循環"), "{e}");
        // 經過 AREF 繞回來
        let e = Layout::parse(&gds(vec![
            ("T", vec![aref("A", 3, 3, &[0, 0, 30, 0, 0, 30])]),
            (
                "A",
                vec![rect(1, 0, 0, 1, 1), aref("B", 2, 2, &[0, 0, 4, 0, 0, 4])],
            ),
            ("B", vec![sref("A", 0, 0, None)]),
        ]))
        .unwrap_err();
        assert!(e.contains("循環"), "{e}");
    }

    #[test]
    fn 攤平爆量不截_檔裡存的超過上限才截() {
        // 100×100 個 C、每個又 100×100 個 D：攤平一億個，檔裡只存一個多邊形
        let bytes = gds(vec![
            ("D", vec![rect(1, 0, 0, 1, 1)]),
            ("C", vec![aref("D", 100, 100, &[0, 0, 200, 0, 0, 200])]),
            ("T", vec![aref("C", 100, 100, &[0, 0, 20000, 0, 0, 20000])]),
        ]);
        let l = parse_limited(&bytes, 1000).unwrap();
        assert!(!l.truncated);
        assert_eq!(l.layers()[0].polygons, 100_000_000);
        let v = l.view(Rect::fit(l.bounds().unwrap(), 500, 500), 500, 500, &[]);
        assert!(!v.dots.is_empty() && v.dots.len() <= 500 * 500 && v.polygons.is_empty());
        // 檔裡真的存了 2000 個：上限 1000 就不再讀
        let els = (0..2000)
            .map(|i| rect(1, i * 10, 0, i * 10 + 5, 5))
            .collect();
        let l = parse_limited(&gds(vec![("T", els)]), 1000).unwrap();
        assert!(l.truncated);
        assert_eq!(l.layers()[0].polygons, 1000);
        // 擺一大堆空結構：沒東西要畫，view 不走進去
        let bytes = gds(vec![
            ("E", vec![]),
            (
                "T",
                vec![aref("E", 32767, 32767, &[0, 0, 32767, 0, 0, 32767])],
            ),
        ]);
        let l = parse_limited(&bytes, MAX_SHAPES).unwrap();
        assert!(!l.truncated && l.bounds().is_none());
        // 十億個疊在同一處（間距 0）：放大看也只畫一個
        let bytes = gds(vec![
            ("D", vec![rect(1, 0, 0, 100, 100)]),
            ("T", vec![aref("D", 32767, 32767, &[0, 0, 0, 0, 0, 0])]),
        ]);
        let l = parse_limited(&bytes, MAX_SHAPES).unwrap();
        let w = Rect {
            x0: 0.0,
            y0: 0.0,
            x1: 100.0,
            y1: 100.0,
        };
        assert_eq!(l.view(w, 100, 100, &[]).polygons.len(), 1);
        // 間距 1、放大到一個單位四個像素：走不完就停在工作量上限，剩下的畫成點
        let bytes = gds(vec![
            ("D", vec![rect(1, 0, 0, 1, 1)]),
            (
                "T",
                vec![aref("D", 32767, 32767, &[0, 0, 32767, 0, 0, 32767])],
            ),
        ]);
        let l = parse_limited(&bytes, MAX_SHAPES).unwrap();
        let w = Rect {
            x0: 0.0,
            y0: 0.0,
            x1: 1000.0,
            y1: 1000.0,
        };
        let lim = Limits {
            work: 50_000,
            ..LIMITS
        };
        let v = l.view_limited(w, 4000, 4000, &[], lim);
        // 大的先切：還沒切到一個一個就到上限，整個視窗都是點（不是只畫前面一角）
        assert!(v.crowded && v.polygons.is_empty());
        let xs = v.dots.iter().map(|d| d.at[0]);
        assert!(xs.clone().min() < Some(100) && xs.max() > Some(900));
    }

    #[test]
    fn aref_大陣列_全圖快_看得到整塊_放大看得到多邊形() {
        let l = Layout::parse(&gds(vec![
            ("C", vec![rect(1, 0, 0, 8, 8), rect(2, 2, 2, 6, 6)]),
            (
                "T",
                vec![aref("C", 2000, 2500, &[0, 0, 20000, 0, 0, 25000])],
            ),
        ]))
        .unwrap();
        assert!(!l.truncated);
        assert_eq!(l.layers()[0].polygons, 5_000_000);
        let b = l.bounds().unwrap();
        assert_eq!((b.x1, b.y1), (19998.0, 24998.0));
        let t0 = std::time::Instant::now();
        let v = l.view(Rect::fit(b, 1000, 800), 1000, 800, &[]);
        let took = t0.elapsed();
        assert!(took.as_secs() < 5, "全圖 view 花了 {took:?}");
        assert!(v.polygons.len() <= MAX_VIEW_POLYGONS && v.dots.len() <= 1000 * 800);
        // 點鋪滿整個陣列，不是只有前面一部分；同一像素留編號大的圖層
        let d = &v.dots;
        assert!(d.iter().all(|d| d.layer == 1));
        let xs = (
            d.iter().map(|d| d.at[0]).min(),
            d.iter().map(|d| d.at[0]).max(),
        );
        let ys = (
            d.iter().map(|d| d.at[1]).min(),
            d.iter().map(|d| d.at[1]).max(),
        );
        assert!(xs.0 < Some(200) && xs.1 > Some(19800), "{xs:?}");
        assert!(ys.0 < Some(200) && ys.1 > Some(24800), "{ys:?}");
        // 放大到右上角：10×10 個，每個兩個多邊形
        let w = Rect {
            x0: 19_900.0,
            y0: 24_900.0,
            x1: 20_000.0,
            y1: 25_000.0,
        };
        let v = l.view(w, 100, 100, &[]);
        assert_eq!((v.polygons.len(), v.dots.len(), v.crowded), (200, 0, false));
        assert!(v.points.contains(&[19998, 24998]) && v.points.contains(&[19992, 24992]));
    }

    #[test]
    fn 前一塊很多_後一塊少_全圖兩塊都看得到() {
        // 舊做法攤平 100 萬個、上限 1000 就停在 A 裡，B 整塊不見；現在檔裡只存兩個多邊形
        let bytes = gds(vec![
            ("D", vec![rect(1, 0, 0, 5, 5)]),
            (
                "A",
                vec![aref("D", 1000, 1000, &[0, 0, 10000, 0, 0, 10000])],
            ),
            ("B", vec![rect(2, 0, 0, 10000, 10000)]),
            ("T", vec![sref("A", 0, 0, None), sref("B", 20000, 0, None)]),
        ]);
        let l = parse_limited(&bytes, 1000).unwrap();
        assert!(!l.truncated);
        let w = Rect::fit(l.bounds().unwrap(), 300, 100);
        // 工作量上限壓很小也一樣：大的（B、A 的大段）先走，剩下的畫成點
        for work in [MAX_VIEW_WORK, 20] {
            let lim = Limits {
                polys: 10,
                texts: 10,
                work,
                ..LIMITS
            };
            let v = l.view_limited(w, 300, 100, &[], lim);
            assert!(v.polygons.iter().any(|p| p.layer == 1), "work {work}");
            let ax: Vec<_> = (v.dots.iter())
                .filter(|d| d.layer == 0)
                .map(|d| d.at[0])
                .collect();
            let (lo, hi) = (ax.iter().min(), ax.iter().max());
            assert!(
                lo < Some(&3000) && hi > Some(&7000),
                "work {work}：{lo:?}..{hi:?}"
            );
        }
    }

    #[test]
    fn 疊在一起的大多邊形_點數有上限() {
        // 一個 100 點的多邊形（方框四邊各 25 點），頂層 50 個 SREF 疊在同一處：
        // 真的檔是 8190 點×20 萬個，不設點數上限會配十幾 GB
        let mut xy = Vec::new();
        for i in 0..25 {
            xy.extend([i * 40, 0]);
        }
        for i in 0..25 {
            xy.extend([1000, i * 40]);
        }
        for i in 0..25 {
            xy.extend([1000 - i * 40, 1000]);
        }
        for i in 0..25 {
            xy.extend([0, 1000 - i * 40]);
        }
        xy.extend([0, 0]);
        let poly = Element::Boundary(Boundary {
            elflags: None,
            plex: None,
            layer: 1,
            datatype: 0,
            xy: c(&xy),
        });
        let tops = (0..50).map(|_| sref("P", 0, 0, None)).collect();
        let l = Layout::parse(&gds(vec![("P", vec![poly]), ("T", tops)])).unwrap();
        let w = Rect::fit(l.bounds().unwrap(), 100, 100);
        let v = l.view(w, 100, 100, &[]);
        assert_eq!(
            (v.polygons.len(), v.points.len(), v.crowded),
            (50, 5000, false)
        );
        let lim = Limits {
            points: 1000,
            ..LIMITS
        };
        let v = l.view_limited(w, 100, 100, &[], lim);
        // 前 10 個剛好 1000 點，其他 40 個在同一個像素合成一個點
        assert_eq!(
            (v.polygons.len(), v.points.len(), v.dots.len(), v.crowded),
            (10, 1000, 1, true)
        );
    }

    #[test]
    fn 等著走的件數有上限() {
        // A 擺 30 個 B、B 擺 30 個 C，全疊在視窗裡：攤平 900 個
        let bytes = gds(vec![
            ("C", vec![rect(1, 0, 0, 100, 100)]),
            ("B", (0..30).map(|_| sref("C", 0, 0, None)).collect()),
            ("A", (0..30).map(|_| sref("B", 0, 0, None)).collect()),
        ]);
        let l = Layout::parse(&bytes).unwrap();
        let w = Rect::fit(l.bounds().unwrap(), 100, 100);
        let v = l.view(w, 100, 100, &[]);
        assert_eq!((v.polygons.len(), v.crowded), (900, false));
        // 最多排 10 件：排不下的畫成點
        let lim = Limits { heap: 10, ..LIMITS };
        let v = l.view_limited(w, 100, 100, &[], lim);
        assert!(
            v.crowded && v.polygons.len() < 900 && !v.dots.is_empty(),
            "{}",
            v.polygons.len()
        );
    }

    #[test]
    fn 用到的結構算攤平後的個數_頂層標的字_寫成給她看的字() {
        let vdd = Element::Text(Text {
            elflags: None,
            plex: None,
            layer: 5,
            texttype: 0,
            presentation: None,
            pathtype: None,
            width: None,
            strans: None,
            xy: c(&[7, 8]),
            string: "VDD",
        });
        let l = Layout::parse(&gds(vec![
            ("INV", vec![rect(1, 0, 0, 10, 10)]),
            ("ROW", vec![aref("INV", 3, 2, &[0, 0, 60, 0, 0, 40])]),
            (
                "TOP",
                vec![sref("ROW", 0, 0, None), sref("ROW", 0, 100, None), vdd],
            ),
        ]))
        .unwrap();
        assert_eq!(l.used(), [("INV", 12), ("ROW", 2)]);
        assert_eq!(l.labels(), ["VDD"]);
        let tell = |v: Option<&LayoutView>| {
            crate::chip_text::layout(&l, |a, _| (a == 1).then(|| "nwell".into()), v, 9_000)
        };
        // 看整張：不寫範圍
        let all = l.view(Rect::fit(l.bounds().unwrap(), 100, 100), 100, 100, &[]);
        let s = tell(Some(&all));
        assert_eq!(s, tell(None));
        assert!(!s.contains("放大"), "{s}");
        assert!(s.starts_with("版圖，頂層結構：TOP\n大小 "), "{s}");
        assert!(s.contains("INV×12、ROW×2"), "{s}");
        assert!(s.contains("nwell 12 個多邊形、5/0 0 個多邊形"), "{s}");
        assert!(s.contains("線名）：VDD"), "{s}");
        // 放大一區：寫範圍（換成 user unit）、只列範圍裡標的字
        let win = |x0: f64, y0: f64| Rect {
            x0,
            y0,
            x1: x0 + 10.0,
            y1: y0 + 10.0,
        };
        let k = l.db_in_user;
        let near = tell(Some(&l.view(win(2.0, 3.0), 100, 100, &[])));
        let want = format!(
            "看的範圍：x {:.3} 到 {:.3}、y {:.3} 到 {:.3} {}；這一區裡標的字：VDD\n",
            2.0 * k,
            12.0 * k,
            3.0 * k,
            13.0 * k,
            l.unit()
        );
        assert!(near.contains(&want), "{near}");
        let far = tell(Some(&l.view(win(50.0, 100.0), 100, 100, &[])));
        assert!(far.contains("；這一區裡沒有標字\n"), "{far}");
    }

    #[test]
    fn 參照超過層數上限回錯誤() {
        let names: Vec<&'static str> = (0..=MAX_DEPTH + 1)
            .map(|i| &*format!("C{i}").leak())
            .collect();
        let mut cells = vec![(names[0], vec![rect(1, 0, 0, 1, 1)])];
        for i in 1..names.len() {
            cells.push((names[i], vec![sref(names[i - 1], 0, 0, None)]));
        }
        let e = Layout::parse(&gds(cells)).unwrap_err();
        assert!(e.contains("層"), "{e}");
    }

    /// 量真檔：NOOK_GDS_SAMPLE=<路徑> cargo test --release -p nook-core gds::tests::量真檔 -- --ignored --nocapture
    #[test]
    #[ignore]
    fn 量真檔() {
        let Some(path) = std::env::var_os("NOOK_GDS_SAMPLE") else {
            return;
        };
        let t0 = std::time::Instant::now();
        let l = Layout::open(Path::new(&path)).unwrap();
        let read = t0.elapsed();
        let stored: usize = l.cells.iter().map(|c| c.polys.len()).sum();
        let refs: usize = l.cells.iter().map(|c| c.refs.len()).sum();
        let flat: usize = l.layers().iter().map(|i| i.polygons).sum();
        println!(
            "test 量測 讀檔 {read:?}：結構 {} 個、檔裡多邊形 {stored}、參照 {refs}、攤平 {flat}、圖層 {}、截斷 {}",
            l.cells.len(),
            l.layers().len(),
            l.truncated
        );
        let b = l.bounds().unwrap();
        let (pw, ph) = (1600, 1000);
        let full = Rect::fit(b, pw, ph);
        let corner = |k: f64| Rect {
            x0: b.x0,
            y0: b.y0,
            x1: b.x0 + full.width() / k,
            y1: b.y0 + full.height() / k,
        };
        for (name, w) in [
            ("全圖", full),
            ("左下 1/10", corner(10.0)),
            ("左下 1/100", corner(100.0)),
            ("左下 1/1000", corner(1000.0)),
        ] {
            let t = std::time::Instant::now();
            let v = l.view(w, pw, ph, &[]);
            println!(
                "test 量測 {name} view {:?}：多邊形 {}、點 {}、文字 {}、太擠 {}",
                t.elapsed(),
                v.polygons.len(),
                v.dots.len(),
                v.texts.len(),
                v.crowded
            );
        }
    }

    #[test]
    fn 超長文字大量擺放_截短且總量有上限() {
        // 一個 6 萬字的 TEXT 用 AREF 擺 500 萬次：不截會複製出 300GB
        let long: &'static str = "字".repeat(20_000).leak();
        let text = Element::Text(Text {
            elflags: None,
            plex: None,
            layer: 9,
            texttype: 0,
            presentation: None,
            pathtype: None,
            width: None,
            strans: None,
            xy: c(&[0, 0]),
            string: long,
        });
        let bytes = gds(vec![
            ("L", vec![text]),
            ("T", vec![aref("L", 2000, 2500, &[0, 0, 2000, 0, 0, 2500])]),
        ]);
        let l = Layout::parse(&bytes).unwrap();
        assert!(!l.truncated);
        assert_eq!(l.layers()[0].texts, 5_000_000);
        let t = &l.cells[0].texts[0].2;
        assert_eq!(t.chars().count(), MAX_TEXT_CHARS + 1);
        assert!(t.ends_with('…'));
        // 讀檔只存一份；view 每擺一次複製一份，一次最多 MAX_VIEW_TEXTS 個
        let w = |x1: f64| Rect {
            x0: 0.0,
            y0: 0.0,
            x1,
            y1: x1,
        };
        let v = l.view(w(10.0), 1000, 1000, &[]);
        assert_eq!(v.texts.len(), 121);
        assert!(v.texts.iter().all(|x| &x.text == t));
        let v = l.view(w(100.0), 1000, 1000, &[]);
        assert!(v.texts.is_empty() && v.crowded);
        let v = l.view(w(2500.0), 1000, 1000, &[]);
        assert!(v.texts.is_empty() && !v.dots.is_empty());
    }

    #[test]
    fn 壞檔截斷檔回錯誤不當掉() {
        let ok = gds(vec![
            ("C", vec![rect(1, 0, 0, 10, 10)]),
            (
                "T",
                vec![
                    sref("C", 1, 2, strans(true, 2.0, 30.0)),
                    aref("C", 2, 2, &[0, 0, 40, 0, 0, 40]),
                ],
            ),
        ]);
        assert!(Layout::parse(&ok).is_ok());
        for n in 0..ok.len() {
            assert!(Layout::parse(&ok[..n]).is_err(), "截在 {n} 應該是錯誤");
        }
        // 每個 byte 改掉：結果不管，只要不 panic
        for i in 0..ok.len() {
            for b in [0x00, 0xff, 0x80] {
                let mut bad = ok.clone();
                bad[i] = b;
                if let Ok(l) = parse_limited(&bad, 10_000) {
                    if let Some(b) = l.bounds() {
                        let _ = l.view(Rect::fit(b, 50, 50), 50, 50, &[]);
                    }
                }
            }
        }
        assert!(Layout::parse(b"not a gds file at all").is_err());
    }

    #[test]
    fn 惡意的檔都回錯誤() {
        let err = |b: &[u8], want: &str| {
            let e = Layout::parse(b).unwrap_err();
            assert!(e.contains(want), "{want}：{e}");
        };
        let one = || vec![rect(1, 0, 0, 1, 1)];
        // 一格重複 32767×32767 次（空的結構也一樣）
        for cell in [one(), vec![]] {
            let big = aref("D", 32767, 32767, &[0, 0, 32767, 0, 0, 32767]);
            err(&gds(vec![("D", cell), ("T", vec![big])]), "重複");
        }
        // 座標超大：放大幾十萬倍
        let huge = sref("D", 0, 0, strans(false, 900_000.0, 0.0));
        err(
            &gds(vec![
                ("D", vec![rect(1, 0, 0, 10_000, 10_000)]),
                ("T", vec![huge]),
            ]),
            "座標",
        );
        // 子結構先超出範圍、疊很多層也不會算出無限大
        let names: Vec<&'static str> = (0..60).map(|i| &*format!("M{i}").leak()).collect();
        let mut cells = vec![(names[0], one())];
        for i in 1..names.len() {
            let r = sref(names[i - 1], 0, 0, strans(false, 900_000.0, 30.0));
            cells.push((names[i], vec![r]));
        }
        err(&gds(cells), "座標");
        // 結構太多、圖層太多
        let many: Vec<_> = (0..=MAX_CELLS)
            .map(|i| (&*format!("E{i}").leak(), vec![]))
            .collect();
        err(&gds(many), "結構超過");
        let layers = (0..=MAX_LAYERS as i16)
            .map(|i| rect(i, 0, 0, 1, 1))
            .collect();
        err(&gds(vec![("T", layers)]), "圖層超過");
    }

    #[test]
    fn 開檔_超過上限回錯誤() {
        let dir = std::env::temp_dir().join(format!("nook-gds-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let small = dir.join("a.gds");
        std::fs::write(&small, gds(vec![("T", vec![rect(1, 0, 0, 1, 1)])])).unwrap();
        assert_eq!(Layout::open(&small).unwrap().layers().len(), 1);
        let big = dir.join("big.gds");
        std::fs::File::create(&big)
            .unwrap()
            .set_len(MAX_FILE + 1)
            .unwrap(); // 稀疏檔，不佔磁碟
        assert!(Layout::open(&big).unwrap_err().contains("1GB"));
        assert!(Layout::open(&dir.join("none.gds")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 全圖_縮放_平移_量距離() {
        let b = Rect {
            x0: 0.0,
            y0: 0.0,
            x1: 1000.0,
            y1: 500.0,
        };
        let w = Rect::fit(b, 200, 200);
        assert!(w.x0 < 0.0 && w.x1 > 1000.0 && w.y0 < 0.0 && w.y1 > 500.0);
        assert!((w.width() - w.height()).abs() < 1e-9, "長寬比跟畫面一樣");
        // 滑鼠底下那點縮放後不動
        let (mx, my) = (50.0, 150.0);
        let before = w.px_to_db(200, 200, mx, my);
        let z = w.zoom_at(200, 200, mx, my, 4.0);
        let after = z.px_to_db(200, 200, mx, my);
        assert!((before[0] - after[0]).abs() < 1e-6 && (before[1] - after[1]).abs() < 1e-6);
        assert!((z.width() - w.width() / 4.0).abs() < 1e-6);
        // 往右下拖 10 像素：原本在 (0,0) 像素的點跑到 (10,10)
        let p = w.px_to_db(200, 200, 0.0, 0.0);
        let q = w.pan(200, 200, 10.0, 10.0).px_to_db(200, 200, 10.0, 10.0);
        assert!((p[0] - q[0]).abs() < 1e-9 && (p[1] - q[1]).abs() < 1e-9);
        // 縮到底停在 1 個資料庫單位
        assert!(w.zoom_at(200, 200, 0.0, 0.0, 1e12).width() >= 1.0 - 1e-9);

        let l = Layout::parse(&gds(vec![("T", vec![rect(1, 0, 0, 1, 1)])])).unwrap();
        assert!((l.distance([0.0, 0.0], [3000.0, 4000.0]) - 5.0).abs() < 1e-9);
        assert_eq!(l.unit(), "µm");
    }
}
