//! 電路圖（#680 7e，xschem .sch）：core 展開好的導線、線、方框、圓弧、多邊形、文字，照 Camera 畫成 qt-chart 的 Prim（CSS 像素、pr=1）。
//! 座標是整張圖的座標、y 朝下；螢幕 = 圖 × scale + (ox, oy)。顏色照 xschem 預設：導線、符號、腳位、文字各一色。
//! 型別跟 core 的 sch.rs 欄位一樣（不互相依賴，桌面那邊 map）。同一類的線合成一條路徑；畫面外的、小到看不見的圖元不畫。
//! 字高照 xschem.h：FONTHEIGHT（基線上 40）× yscale × 縮放；沒置中的字 (x, y) 是字框上緣，基線在下面一個 FONTHEIGHT。
//! 直的字（rot 1／3，電腦版的 Prim::Text 不能旋轉）改成橫著寫：同一組（名字、值、m=1）照閱讀順序一行一個疊在原本起寫的地方（[`upright`]）。
//! 已知限制（shortcut）：字寬照系統字型、不是 xschem 的向量字，跟 xschem 的字寬會有出入。
use nook_core::circuit::Walk;
use nook_core::{netlist, sch as cs};
use qt_chart::render::text::make_font;
use qt_chart::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};

pub const WIRE_LAYER: u8 = 1;
pub const TEXT_LAYER: u8 = 3;
pub const SYM_LAYER: u8 = 4;
pub const PIN_LAYER: u8 = 5;
pub const NAME_LAYER: u8 = 250;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fill {
    None,
    /// xschem 的斜線網點：畫成淡填色
    Pattern,
    Full,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Wire {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        label: Option<String>,
    },
    Line {
        layer: u8,
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
    },
    Rect {
        layer: u8,
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        fill: Fill,
    },
    /// start 從 3 點鐘方向、在畫面上逆時針量（度）；sweep 360 是整圈
    Arc {
        layer: u8,
        cx: f64,
        cy: f64,
        r: f64,
        start: f64,
        sweep: f64,
        fill: Fill,
    },
    Poly {
        layer: u8,
        pts: Vec<(f64, f64)>,
        fill: Fill,
    },
    Text {
        layer: u8,
        x: f64,
        y: f64,
        rot: u8,
        flip: bool,
        xscale: f64,
        yscale: f64,
        hcenter: bool,
        vcenter: bool,
        text: String,
    },
}

/// 螢幕 = 圖 × scale + (ox, oy)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub scale: f64,
    pub ox: f64,
    pub oy: f64,
}

/// 這個畫面的顏色，0xRRGGBB
#[derive(Clone, Copy, Debug)]
pub struct SchColors {
    pub bg: u32,
    pub fg: u32,
    pub muted: u32,
    pub wire: u32,
    pub symbol: u32,
    pub pin: u32,
    pub text: u32,
}

fn css(c: u32) -> String {
    format!("#{:06x}", c & 0xff_ffff)
}

fn rgba(c: u32, a: f64) -> String {
    format!(
        "rgba({}, {}, {}, {a})",
        (c >> 16) & 0xff,
        (c >> 8) & 0xff,
        c & 0xff
    )
}

/// xschem.h 的 FONTHEIGHT：字在基線上面的高（圖座標、字大小 1）；字框上緣到基線就是這個
const FONTHEIGHT: f64 = 40.0;
/// 大寫字高大約是字級的這麼多，用來從 FONTHEIGHT 換成 CSS 字級
const CAP: f64 = 0.72;
const MIN_TEXT_PX: f64 = 5.0;
const MAX_TEXT_PX: f64 = 48.0;
/// 埠名的字再小也畫 9px；縮到比這個倍率還小時框擠在一起，照一般的字不畫
const NAME_PX: f64 = 9.0;
const NAME_MIN_SCALE: f64 = 0.25;
/// 電晶體圖的網路名（閘極接誰、輸入輸出、電源）：圖只靠名字接起來，整張縮進手機也要看得到。
/// 再縮下去名字會撞到隔壁欄，照一般的字不畫
pub const TAG_LAYER: u8 = 251;
const TAG_PX: f64 = 8.0;
const TAG_MIN_SCALE: f64 = 0.22;
/// 一打開的倍率下限：寬的電晶體圖在手機整張放進去會小到沒有名字
const TAG_HOME: f64 = 0.24;

/// 一打開的鏡頭：整張放進去；有網路名的圖要是因此小到看不到名字，改用看得到的倍率、從左上角開始拖
pub fn home(shapes: &[Shape], b: nook_core::sch::Bounds, w: f64, h: f64) -> nook_core::sch::Camera {
    let mut cam = nook_core::sch::Camera::fit(b, w, h);
    let tagged =
        || (shapes.iter()).any(|s| matches!(s, Shape::Text { layer, .. } if *layer == TAG_LAYER));
    if cam.scale < TAG_HOME && tagged() {
        cam.scale = TAG_HOME;
        // 放得下的那一邊置中，放不下的從頭開始
        let at = |lo: f64, hi: f64, room: f64| {
            ((room - (hi - lo) * TAG_HOME) / 2.0).max(4.0) - lo * TAG_HOME
        };
        (cam.ox, cam.oy) = (at(b.x1, b.x2, w), at(b.y1, b.y2, h));
    }
    cam
}

/// 程式自己放的鏡頭：按過「全部」（`whole`）是整張，不然是一打開的樣子 [`home`]
pub fn place(
    shapes: &[Shape],
    b: nook_core::sch::Bounds,
    whole: bool,
    (w, h): (f64, f64),
) -> nook_core::sch::Camera {
    if whole {
        nook_core::sch::Camera::fit(b, w, h)
    } else {
        home(shapes, b, w, h)
    }
}

/// 畫面從 `old` 變成 `new`：還沒放過、或鏡頭還停在程式放的地方就重放，回新的；
/// 使用者自己拖過、縮放過的不動，回 None
pub fn refit(
    shapes: &[Shape],
    b: Option<nook_core::sch::Bounds>,
    whole: bool,
    cam: Option<nook_core::sch::Camera>,
    old: (f64, f64),
    new: (f64, f64),
) -> Option<nook_core::sch::Camera> {
    let b = b?;
    let still = cam.is_none_or(|c| old != new && c == place(shapes, b, whole, old));
    still.then(|| place(shapes, b, whole, new))
}

/// 網表埠框的半高（圖座標）
const NAME_BOX_HALF: f64 = 11.0;

impl Camera {
    pub(crate) fn pt(&self, x: f64, y: f64) -> (f64, f64) {
        (x * self.scale + self.ox, y * self.scale + self.oy)
    }
}

struct Clip {
    w: f64,
    h: f64,
}

impl Clip {
    /// 螢幕上的範圍跟畫面完全沒交集
    fn out(&self, x1: f64, y1: f64, x2: f64, y2: f64) -> bool {
        x1.max(x2) < -2.0
            || x1.min(x2) > self.w + 2.0
            || y1.max(y2) < -2.0
            || y1.min(y2) > self.h + 2.0
    }
}

fn layer_color(layer: u8, c: &SchColors) -> u32 {
    match layer {
        WIRE_LAYER => c.wire,
        TEXT_LAYER | NAME_LAYER => c.text,
        SYM_LAYER | TAG_LAYER => c.symbol,
        PIN_LAYER => c.pin,
        _ => c.fg,
    }
}

fn fill_prim(path: Vec<PathOp>, color: u32, fill: Fill) -> Option<Prim> {
    let a = match fill {
        Fill::None => return None,
        Fill::Pattern => 0.18,
        Fill::Full => 0.55,
    };
    Some(Prim::Fill {
        path,
        color: rgba(color, a),
    })
}

/// 螢幕 (x, y) 附近 4 像素內最近的導線的網路名（滑過導線顯示用）；沒碰到或導線沒名字回 None
pub fn wire_label_at<'a>(shapes: &'a [Shape], cam: &Camera, x: f64, y: f64) -> Option<&'a str> {
    let mut best: Option<(f64, &str)> = None;
    for sh in shapes {
        let Shape::Wire {
            x1,
            y1,
            x2,
            y2,
            label: Some(l),
            ..
        } = sh
        else {
            continue;
        };
        let (ax, ay) = cam.pt(*x1, *y1);
        let (bx, by) = cam.pt(*x2, *y2);
        let (dx, dy) = (bx - ax, by - ay);
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 0.0 {
            (((x - ax) * dx + (y - ay) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let d = (x - ax - t * dx).hypot(y - ay - t * dy);
        if d <= 4.0 && best.is_none_or(|(b, _)| d < b) {
            best = Some((d, l));
        }
    }
    best.map(|(_, l)| l)
}

/// 網路高亮：`idx` 是 shapes 裡屬於同一條網路的導線索引（core 算），畫成亮色粗線加兩端圓點；不是導線或越界的略過
pub fn net_prims(
    shapes: &[Shape],
    idx: &[usize],
    cam: &Camera,
    w: f64,
    h: f64,
    color: u32,
) -> Vec<Prim> {
    let clip = Clip { w, h };
    let mut path = vec![];
    let mut dots = vec![];
    for i in idx {
        let Some(Shape::Wire { x1, y1, x2, y2, .. }) = shapes.get(*i) else {
            continue;
        };
        let (a, b) = (cam.pt(*x1, *y1), cam.pt(*x2, *y2));
        if !(a.0.is_finite() && a.1.is_finite() && b.0.is_finite() && b.1.is_finite())
            || clip.out(a.0, a.1, b.0, b.1)
        {
            continue;
        }
        path.push(PathOp::MoveTo(a.0, a.1));
        path.push(PathOp::LineTo(b.0, b.1));
        for p in [a, b] {
            dots.push(Prim::Rect {
                x: p.0 - 2.5,
                y: p.1 - 2.5,
                w: 5.0,
                h: 5.0,
                color: css(color),
            });
        }
    }
    if path.is_empty() {
        return vec![];
    }
    let mut out = vec![Prim::Stroke {
        path,
        color: rgba(color, 0.3),
        width: 7.0,
        dash: vec![],
        cap: LineCap::Round,
    }];
    out.extend(dots);
    out
}

/// 一行到下一行是字級的幾倍：照 xschem 的（字高 40＋下緣 15＋留白 10），整段指令才不會比原檔長
const LINE: f64 = (FONTHEIGHT + 15.0 + 10.0) / FONTHEIGHT * CAP;
/// 同一組直字的欄距最多這麼遠（圖座標）；res.sym 是 12.5
const COLUMN_GAP: f64 = 40.0;

/// 直字橫著寫要放哪：shapes 的索引 → (中線的圖座標 x, 這一組第幾行的頂端離起寫點幾倍行高)。
/// 直排時一欄一欄的（名字、值、m=1）在清單裡相鄰、同方向、同一個起寫高度；照閱讀順序疊成幾行：
/// rot 1 由右到左、rot 3 由左到右；往下長還是往上長看字串方向：rot 1 往下、rot 3 往上，翻轉的相反
fn upright(shapes: &[Shape]) -> std::collections::HashMap<usize, (f64, f64)> {
    let key = |i: usize| match &shapes[i] {
        Shape::Text {
            rot: r @ (1 | 3),
            x,
            y,
            flip,
            hcenter,
            ..
        } => Some((*r, *flip, *x, *y, *hcenter)),
        _ => None,
    };
    let mut at = std::collections::HashMap::new();
    let mut i = 0;
    while i < shapes.len() {
        let Some((rot, flip, mut x, y, hcenter)) = key(i) else {
            i += 1;
            continue;
        };
        let mut group = vec![(i, x)];
        while let Some((r, nf, nx, ny, nh)) = (i + group.len() < shapes.len())
            .then(|| key(i + group.len()))
            .flatten()
        {
            if r != rot
                || nf != flip
                || nh != hcenter
                || (ny - y).abs() > 0.01
                || (nx - x).abs() > COLUMN_GAP
            {
                break;
            }
            x = nx;
            group.push((i + group.len(), nx));
        }
        i += group.len();
        group.sort_by(|a, b| a.1.total_cmp(&b.1));
        if rot == 1 {
            group.reverse();
        }
        let rows = |i: usize| match &shapes[i] {
            Shape::Text { text, .. } => text.lines().count(),
            _ => 0,
        };
        let n = group.iter().map(|g| rows(g.0)).sum::<usize>() as f64;
        let mid = group.iter().map(|g| g.1).sum::<f64>() / group.len() as f64;
        let up = if hcenter {
            n / 2.0
        } else if (rot == 3) != flip {
            n
        } else {
            0.0
        };
        let mut line = 0;
        for (idx, _) in group {
            at.insert(idx, (mid, line as f64 - up));
            line += rows(idx);
        }
    }
    at
}

/// 畫 w×h 的電路圖。`sel` 是滑鼠停著的元件範圍（圖座標 x1,y1,x2,y2），畫一圈外框
pub fn prims(
    shapes: &[Shape],
    cam: &Camera,
    w: f64,
    h: f64,
    c: &SchColors,
    sel: Option<(f64, f64, f64, f64)>,
) -> Vec<Prim> {
    let clip = Clip { w, h };
    let s = cam.scale;
    let mut out = vec![];
    // 同色的線合成一條路徑：導線、符號、腳位、文字層、其他各一條
    let mut lines: [Vec<PathOp>; 5] = Default::default();
    let slot = |layer: u8| match layer {
        WIRE_LAYER => 0,
        SYM_LAYER => 1,
        PIN_LAYER => 2,
        TEXT_LAYER => 3,
        _ => 4,
    };
    let mut over: Vec<Prim> = vec![]; // 填色、文字：畫在線的上面或下面都行，放最後
    let font = |px: f64| make_font(px, "sans-serif", None);
    let stacked = upright(shapes);
    for (at, sh) in shapes.iter().enumerate() {
        match sh {
            Shape::Wire {
                x1,
                y1,
                x2,
                y2,
                label: _,
            } => {
                let ((a, b), (d, e)) = (cam.pt(*x1, *y1), cam.pt(*x2, *y2));
                if clip.out(a, b, d, e) {
                    continue;
                }
                lines[0].extend([PathOp::MoveTo(a, b), PathOp::LineTo(d, e)]);
                // lab= 的網路名 xschem 不畫在導線上（腳位標籤符號自己有字），畫了會疊在元件上；label 留給之後滑過導線顯示
            }
            Shape::Line {
                layer,
                x1,
                y1,
                x2,
                y2,
            } => {
                let ((a, b), (d, e)) = (cam.pt(*x1, *y1), cam.pt(*x2, *y2));
                if !clip.out(a, b, d, e) {
                    lines[slot(*layer)].extend([PathOp::MoveTo(a, b), PathOp::LineTo(d, e)]);
                }
            }
            Shape::Rect {
                layer,
                x1,
                y1,
                x2,
                y2,
                fill,
            } => {
                let ((a, b), (d, e)) = (cam.pt(*x1, *y1), cam.pt(*x2, *y2));
                if clip.out(a, b, d, e) {
                    continue;
                }
                let path = vec![
                    PathOp::MoveTo(a, b),
                    PathOp::LineTo(d, b),
                    PathOp::LineTo(d, e),
                    PathOp::LineTo(a, e),
                    PathOp::Close,
                ];
                over.extend(fill_prim(path.clone(), layer_color(*layer, c), *fill));
                lines[slot(*layer)].extend(path);
            }
            Shape::Arc {
                layer,
                cx,
                cy,
                r,
                start,
                sweep,
                fill,
            } => {
                let ((px, py), pr) = (cam.pt(*cx, *cy), r * s);
                if clip.out(px - pr, py - pr, px + pr, py + pr) {
                    continue;
                }
                // 壞值（非有限、半徑 0、負的）不畫；sweep 夾在 0–360（桌面 qt-chart-gpui 照角度差切段，不夾會切出無限多段）
                if ![*cx, *cy, *r, *start, *sweep].iter().all(|v| v.is_finite())
                    || *r <= 0.0
                    || *sweep <= 0.0
                {
                    continue;
                }
                // xschem 的角度在畫面上逆時針；canvas 的 arc 角度順時針，所以取負、用逆時針畫
                let (a0, a1) = (
                    (-start).to_radians(),
                    (-(start + sweep.min(360.0))).to_radians(),
                );
                let mut path = vec![PathOp::MoveTo(px + pr * a0.cos(), py + pr * a0.sin())];
                path.push(PathOp::Arc(px, py, pr, a0, a1, true));
                if *fill != Fill::None {
                    path.push(PathOp::Close);
                }
                over.extend(fill_prim(path.clone(), layer_color(*layer, c), *fill));
                lines[slot(*layer)].extend(path);
            }
            Shape::Poly { layer, pts, fill } => {
                let sp: Vec<_> = pts.iter().map(|(x, y)| cam.pt(*x, *y)).collect();
                let (lo_x, hi_x) = sp
                    .iter()
                    .fold((f64::MAX, f64::MIN), |m, p| (m.0.min(p.0), m.1.max(p.0)));
                let (lo_y, hi_y) = sp
                    .iter()
                    .fold((f64::MAX, f64::MIN), |m, p| (m.0.min(p.1), m.1.max(p.1)));
                if sp.len() < 2
                    || !sp.iter().all(|p| p.0.is_finite() && p.1.is_finite())
                    || clip.out(lo_x, lo_y, hi_x, hi_y)
                {
                    continue;
                }
                let mut path: Vec<PathOp> = sp
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        if i == 0 {
                            PathOp::MoveTo(p.0, p.1)
                        } else {
                            PathOp::LineTo(p.0, p.1)
                        }
                    })
                    .collect();
                if *fill != Fill::None {
                    path.push(PathOp::Close);
                }
                over.extend(fill_prim(path.clone(), layer_color(*layer, c), *fill));
                lines[slot(*layer)].extend(path);
            }
            Shape::Text {
                layer,
                x,
                y,
                rot,
                flip,
                xscale: _,
                yscale,
                hcenter,
                vcenter,
                text,
            } => {
                let asc = FONTHEIGHT * yscale * s;
                let mut px = (asc / CAP).min(MAX_TEXT_PX);
                // 撐大的名字比框寬，寫在框裡框線會穿過字：改寫在框的上面
                let mut lift = 0.0;
                if *layer == NAME_LAYER && s >= NAME_MIN_SCALE && px < NAME_PX {
                    px = NAME_PX;
                    lift = NAME_BOX_HALF * s + px * 0.55;
                }
                if *layer == TAG_LAYER && s >= TAG_MIN_SCALE {
                    px = px.max(TAG_PX);
                }
                let (sx, sy) = cam.pt(*x, *y);
                if !px.is_finite() || px < MIN_TEXT_PX || text.is_empty() {
                    continue;
                }
                // 原檔換行的照樣分行（Prim::Text 只畫一行）；(x, first) 是第一行，往下一行加 step
                let step = px * LINE;
                let below = asc.min(px * CAP); // 字框上緣到基線
                let rows = text.lines().count();
                let (x, first, half, align, baseline) = match stacked.get(&at) {
                    Some(&(mid, line)) => (
                        cam.pt(mid, *y).0,
                        sy + line * step + below,
                        // 字寬在這裡量不到，抓寬一點，畫面外的才不畫
                        px * text.chars().count() as f64 / 2.0,
                        TextAlign::Center,
                        TextBaseline::Alphabetic,
                    ),
                    None => (
                        sx,
                        // 沒置中：(x, y) 是字框上緣，Prim 沒有 top 基線，往下推一個字高當字基線。
                        // rot 2 是轉了半圈：(x, y) 是字框下緣，最後一行的基線在它上面一個下緣
                        if *vcenter {
                            sy - step * (rows as f64 - 1.0) / 2.0
                        } else if *rot == 2 {
                            sy - below * 15.0 / FONTHEIGHT - step * (rows as f64 - 1.0)
                        } else {
                            sy + below
                        },
                        0.0,
                        // 往左長：翻轉或轉半圈（兩個都有就抵消）
                        if *hcenter {
                            TextAlign::Center
                        } else if *flip != (*rot == 2) {
                            TextAlign::Right
                        } else {
                            TextAlign::Left
                        },
                        if *vcenter {
                            TextBaseline::Middle
                        } else {
                            TextBaseline::Alphabetic
                        },
                    ),
                };
                for (i, row) in text.lines().enumerate() {
                    let y = first + i as f64 * step - lift;
                    if row.is_empty() || clip.out(x - half, y - px, x + half, y + px) {
                        continue;
                    }
                    over.push(Prim::Text {
                        text: row.to_string(),
                        x,
                        y,
                        font: font(px),
                        color: css(layer_color(*layer, c)),
                        align,
                        baseline,
                    });
                }
            }
        }
    }
    let widths = [
        (c.wire, 1.5),
        (c.symbol, 1.2),
        (c.pin, 1.2),
        (c.text, 1.0),
        (c.fg, 1.0),
    ];
    for (path, (color, width)) in lines.into_iter().zip(widths) {
        if !path.is_empty() {
            out.push(Prim::Stroke {
                path,
                color: css(color),
                width,
                dash: vec![],
                cap: LineCap::Round,
            });
        }
    }
    out.extend(over);
    if let Some((x1, y1, x2, y2)) = sel {
        let ((a, b), (d, e)) = (cam.pt(x1, y1), cam.pt(x2, y2));
        out.push(Prim::Stroke {
            path: vec![
                PathOp::MoveTo(a, b),
                PathOp::LineTo(d, b),
                PathOp::LineTo(d, e),
                PathOp::LineTo(a, e),
                PathOp::Close,
            ],
            color: css(c.fg),
            width: 1.0,
            dash: vec![4.0, 3.0],
            cap: LineCap::Butt,
        });
    }
    out
}

/// 只有模擬時才有值的字（xschem 圖層 15），開檔看的時候是空殼，不畫
const SIM_LAYER: u8 = 15;

/// 一張電路圖。`src`、`go` 跟 `view.instances` 一一對應，只有 Yosys 的網表有，其他是空的
pub struct Opened {
    /// 圖元搬到 `shapes` 了，這裡的 shapes 是空的
    pub view: cs::SchView,
    pub shapes: Vec<Shape>,
    pub src: Vec<Option<netlist::Src>>,
    pub go: Vec<Option<netlist::Go>>,
}

impl From<netlist::Circuit> for Opened {
    fn from(c: netlist::Circuit) -> Self {
        let mut view = c.view;
        let shapes = std::mem::take(&mut view.shapes);
        let shapes = shapes.into_iter().filter_map(from_core).collect();
        Opened {
            view,
            shapes,
            src: c.src,
            go: c.go,
        }
    }
}

/// 讀 .sch、Yosys 的網表、標準元件的電晶體網表（.spice）；電腦、手機同一支。錯誤是給人看的一句話
/// 網表多給一個 [`Walk`]：點子模組進去、換一個點往回看
pub fn open(path: &std::path::Path) -> Result<(Opened, Option<Walk>), String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let raw = || std::fs::read_to_string(path).map_err(|e| format!("{name}：讀不了（{e}）"));
    if nook_core::eda::is_net(&name) {
        let (walk, c) = Walk::read(&raw()?)?;
        return Ok((c.into(), Some(walk)));
    }
    let view = if path.extension().is_some_and(|e| e == "spice") {
        crate::cmos::view(&raw()?)?
    } else {
        cs::SchView::open(path).map_err(|e| format!("{name}：{e}"))?
    };
    let c = netlist::Circuit {
        view,
        ..Default::default()
    };
    Ok((c.into(), None))
}

/// core 的圖元換成這裡的（欄位一樣），電腦版和手機共用；模擬才有的字丟掉
pub fn from_core(s: cs::Shape) -> Option<Shape> {
    let fill = |f: cs::Fill| match f {
        cs::Fill::None => Fill::None,
        cs::Fill::Pattern => Fill::Pattern,
        cs::Fill::Full => Fill::Full,
    };
    Some(match s {
        cs::Shape::Wire {
            x1,
            y1,
            x2,
            y2,
            label,
        } => Shape::Wire {
            x1,
            y1,
            x2,
            y2,
            label,
        },
        cs::Shape::Line { layer, .. }
        | cs::Shape::Rect { layer, .. }
        | cs::Shape::Arc { layer, .. }
        | cs::Shape::Poly { layer, .. }
        | cs::Shape::Text { layer, .. }
            if layer == SIM_LAYER =>
        {
            return None
        }
        cs::Shape::Line {
            layer,
            x1,
            y1,
            x2,
            y2,
        } => Shape::Line {
            layer,
            x1,
            y1,
            x2,
            y2,
        },
        cs::Shape::Rect {
            layer,
            x1,
            y1,
            x2,
            y2,
            fill: f,
        } => Shape::Rect {
            layer,
            x1,
            y1,
            x2,
            y2,
            fill: fill(f),
        },
        cs::Shape::Arc {
            layer,
            cx,
            cy,
            r,
            start,
            sweep,
            fill: f,
        } => Shape::Arc {
            layer,
            cx,
            cy,
            r,
            start,
            sweep,
            fill: fill(f),
        },
        cs::Shape::Poly {
            layer,
            pts,
            fill: f,
        } => Shape::Poly {
            layer,
            pts,
            fill: fill(f),
        },
        cs::Shape::Text {
            layer,
            x,
            y,
            rot,
            flip,
            xscale,
            yscale,
            hcenter,
            vcenter,
            text,
        } => Shape::Text {
            layer,
            x,
            y,
            rot,
            flip,
            xscale,
            yscale,
            hcenter,
            vcenter,
            text,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const C: SchColors = SchColors {
        bg: 0xffffff,
        fg: 0x111111,
        muted: 0x777777,
        wire: 0x008800,
        symbol: 0x0000cc,
        pin: 0xcc0000,
        text: 0x333333,
    };
    const CAM: Camera = Camera {
        scale: 2.0,
        ox: 10.0,
        oy: 20.0,
    };

    // mutation：「全部」換大小後跳回看得到名字的倍率、拖過的也重放、沒按過的跟著變整張 → 紅
    #[test]
    fn 畫面大小變了_程式放的才重放() {
        let b = nook_core::sch::Bounds {
            x1: 0.0,
            y1: 0.0,
            x2: 4000.0,
            y2: 400.0,
        };
        let name = Shape::Text {
            layer: TAG_LAYER,
            x: 0.0,
            y: 0.0,
            rot: 0,
            flip: false,
            xscale: 1.0,
            yscale: 1.0,
            hcenter: false,
            vcenter: false,
            text: "net1".into(),
        };
        let s = [name];
        // 展開時兩種放法一樣大，折起來才分得出來
        let (wide, thin) = ((1200.0, 700.0), (460.0, 360.0));
        let at = |whole, cam, old, new| refit(&s, Some(b), whole, cam, old, new);
        assert_eq!(place(&s, b, true, wide), place(&s, b, false, wide));
        for whole in [true, false] {
            let first = at(whole, None, (0.0, 0.0), wide);
            assert_eq!(first, Some(place(&s, b, whole, wide)));
            assert_eq!(at(whole, first, wide, wide), None);
            let folded = at(whole, first, wide, thin).unwrap();
            assert_eq!(folded.scale < TAG_HOME, whole, "{}", folded.scale);
            let mut mine = folded;
            mine.pan(5.0, 0.0);
            assert_eq!(at(whole, Some(mine), thin, wide), None);
        }
        assert_eq!(refit(&s, None, true, None, wide, thin), None);
    }

    fn strokes<'a>(ps: &'a [Prim], color: &str) -> Vec<&'a Vec<PathOp>> {
        ps.iter()
            .filter_map(|p| match p {
                Prim::Stroke { path, color: c, .. } if c == color => Some(path),
                _ => None,
            })
            .collect()
    }

    // mutation：埠名沒有 9px 下限、下限套到別的字、縮到很小還硬畫 → 紅
    #[test]
    fn 埠名縮小也畫得出來() {
        let t = |layer, text: &str| Shape::Text {
            layer,
            x: 100.0,
            y: 100.0,
            rot: 0,
            flip: false,
            xscale: 0.2,
            yscale: 0.2,
            hcenter: true,
            vcenter: true,
            text: text.into(),
        };
        let shapes = [t(NAME_LAYER, "clk"), t(TEXT_LAYER, "8")];
        let at = |scale| {
            let cam = Camera {
                scale,
                ox: 0.0,
                oy: 0.0,
            };
            (prims(&shapes, &cam, 400.0, 400.0, &C, None).into_iter())
                .filter_map(|p| match p {
                    Prim::Text { text, font, .. } => Some((text, font)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            at(0.35),
            [("clk".to_string(), make_font(NAME_PX, "sans-serif", None))]
        );
        assert!(at(0.2).is_empty());
        // 撐大的名字寫在框上面（下緣不壓到框頂）；夠大時照舊在框中間
        let y = |scale: f64| {
            let cam = Camera {
                scale,
                ox: 0.0,
                oy: 0.0,
            };
            (prims(&shapes, &cam, 400.0, 400.0, &C, None).iter())
                .find_map(|p| match p {
                    Prim::Text { y, .. } => Some(*y),
                    _ => None,
                })
                .unwrap()
        };
        assert!(y(0.35) + NAME_PX / 2.0 <= (100.0 - NAME_BOX_HALF) * 0.35);
        assert_eq!(y(2.0), 200.0);
        assert_eq!(at(2.0).len(), 2);
    }

    // mutation：沒套 scale／平移、不同層的線混在一條、畫面外的還畫 → 紅
    #[test]
    fn lines_use_camera_and_group_by_layer() {
        let shapes = vec![
            Shape::Wire {
                x1: 0.0,
                y1: 0.0,
                x2: 50.0,
                y2: 0.0,
                label: None,
            },
            Shape::Wire {
                x1: 0.0,
                y1: 10.0,
                x2: 50.0,
                y2: 10.0,
                label: None,
            },
            Shape::Line {
                layer: SYM_LAYER,
                x1: 0.0,
                y1: 0.0,
                x2: 0.0,
                y2: 20.0,
            },
            Shape::Line {
                layer: SYM_LAYER,
                x1: 9999.0,
                y1: 9999.0,
                x2: 9999.0,
                y2: 10000.0,
            },
        ];
        let ps = prims(&shapes, &CAM, 400.0, 300.0, &C, None);
        let w = strokes(&ps, "#008800");
        assert_eq!(w.len(), 1, "導線合成一條");
        assert_eq!(w[0][0], PathOp::MoveTo(10.0, 20.0));
        assert_eq!(w[0][1], PathOp::LineTo(110.0, 20.0));
        let s = strokes(&ps, "#0000cc");
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].len(), 2, "畫面外那條沒畫");
    }

    // mutation：圓弧方向／角度沒取負、整圈 sweep 沒夾、填色沒畫 → 紅
    #[test]
    fn arc_angles_and_fill() {
        let shapes = vec![Shape::Arc {
            layer: SYM_LAYER,
            cx: 0.0,
            cy: 0.0,
            r: 10.0,
            start: 90.0,
            sweep: 360.0,
            fill: Fill::Full,
        }];
        let ps = prims(&shapes, &CAM, 400.0, 300.0, &C, None);
        let s = strokes(&ps, "#0000cc");
        // start=90（xschem 逆時針、畫面上方）→ canvas 角 -90° → 起點在圓心上方：(10, 20-20)
        match s[0][0] {
            PathOp::MoveTo(x, y) => assert!((x - 10.0).abs() < 1e-9 && y.abs() < 1e-9, "{x},{y}"),
            _ => panic!(),
        }
        match s[0][1] {
            PathOp::Arc(_, _, r, a0, a1, ccw) => {
                assert_eq!(r, 20.0);
                assert!(ccw && ((a0 - a1).abs() - std::f64::consts::TAU).abs() < 1e-9);
            }
            _ => panic!(),
        }
        assert!(ps
            .iter()
            .any(|p| matches!(p, Prim::Fill { color, .. } if color.starts_with("rgba(0, 0, 204"))));
    }

    // mutation：距離算成到直線而非線段、超過 4 像素還命中、沒名字的導線也回 → 紅
    #[test]
    fn wire_hover_label() {
        let w = |x1, y1, x2, y2, l: Option<&str>| Shape::Wire {
            x1,
            y1,
            x2,
            y2,
            label: l.map(String::from),
        };
        let shapes = [
            w(0.0, 0.0, 100.0, 0.0, Some("vdd")),
            w(0.0, 50.0, 100.0, 50.0, None),
        ];
        let l = |x, y| wire_label_at(&shapes, &CAM, x, y);
        // CAM：x*2+10、y*2+20 → 第一條在螢幕 y=20（x 10..210），第二條 y=120
        assert_eq!(l(100.0, 23.0), Some("vdd"));
        assert_eq!(l(100.0, 26.0), None, "超過 4 像素");
        assert_eq!(l(260.0, 20.0), None, "線段外");
        assert_eq!(l(100.0, 120.0), None, "沒名字");
    }

    // mutation：不是導線也畫、越界索引 panic、整條沒亮 → 紅
    #[test]
    fn net_highlight() {
        let wire = |x2| Shape::Wire {
            x1: 0.0,
            y1: 0.0,
            x2,
            y2: 0.0,
            label: None,
        };
        let shapes = [wire(10.0), wire(20.0)];
        let ps = net_prims(&shapes, &[0, 1, 99], &CAM, 400.0, 300.0, 0x56c8d8);
        let n = ps.iter().filter(|p| matches!(p, Prim::Rect { .. })).count();
        assert_eq!(n, 4, "兩條導線各兩端一個點");
        assert!(net_prims(&shapes, &[99], &CAM, 400.0, 300.0, 0).is_empty());
    }

    // mutation：不看翻轉（輸入腳位的名字壓在自己的符號上）、rot 2 照 rot 0 畫、翻轉的直字往反方向長 → 紅
    #[test]
    fn flipped_text_grows_the_other_way() {
        let t = |rot, flip| Shape::Text {
            layer: TEXT_LAYER,
            x: 10.0,
            y: 100.0,
            rot,
            flip,
            xscale: 0.4,
            yscale: 0.4,
            hcenter: false,
            vcenter: false,
            text: "OUT".into(),
        };
        let at = |rot, flip| {
            prims(&[t(rot, flip)], &CAM, 800.0, 600.0, &C, None)
                .iter()
                .find_map(|p| match p {
                    Prim::Text { y, align, .. } => Some((*align, *y)),
                    _ => None,
                })
                .unwrap()
        };
        let sy = CAM.pt(0.0, 100.0).1;
        for (rot, flip, align, above) in [
            (0, false, TextAlign::Left, false),
            (0, true, TextAlign::Right, false),
            (2, false, TextAlign::Right, true),
            (2, true, TextAlign::Left, true),
        ] {
            let got = at(rot, flip);
            assert_eq!((got.0, got.1 < sy), (align, above), "rot {rot} flip {flip}");
        }
        for (rot, flip, above) in [
            (1, false, false),
            (1, true, true),
            (3, false, true),
            (3, true, false),
        ] {
            assert_eq!(at(rot, flip).1 < sy, above, "rot {rot} flip {flip}");
        }
    }

    // mutation：翻轉不同的兩欄併成一組、轉半圈的多行字往下長 → 紅
    #[test]
    fn flip_splits_groups_and_half_turn_stacks_upward() {
        let t = |rot, flip, x, text: &str| Shape::Text {
            layer: TEXT_LAYER,
            x,
            y: 100.0,
            rot,
            flip,
            xscale: 0.4,
            yscale: 0.4,
            hcenter: false,
            vcenter: false,
            text: text.into(),
        };
        let at = |shapes: &[Shape]| -> Vec<(f64, f64)> {
            prims(shapes, &CAM, 800.0, 600.0, &C, None)
                .iter()
                .filter_map(|p| match p {
                    Prim::Text { x, y, .. } => Some((*x, *y)),
                    _ => None,
                })
                .collect()
        };
        let two = at(&[t(1, false, 50.0, "a"), t(1, true, 62.5, "b")]);
        assert_eq!(
            (two[0].0, two[1].0),
            (CAM.pt(50.0, 0.0).0, CAM.pt(62.5, 0.0).0),
            "各在自己的欄"
        );
        let (sy, step) = (CAM.pt(0.0, 100.0).1, 65.0 * 0.4 * CAM.scale);
        let half = at(&[t(2, false, 50.0, "one\ntwo")]);
        assert!((half[1].1 - half[0].1 - step).abs() < 1e-9, "{half:?}");
        // 最後一行的基線貼在起寫點上面一個下緣
        assert!(
            (sy - half[1].1 - 15.0 * 0.4 * CAM.scale).abs() < 1e-9,
            "{half:?}"
        );
    }

    // mutation：換行的字整段當一行、行距亂給、起寫點捲出畫面就整段不見、置中只放第一行 → 紅
    #[test]
    fn multiline_text_draws_each_line() {
        let t = |y, vcenter| Shape::Text {
            layer: TEXT_LAYER,
            x: 10.0,
            y,
            rot: 0,
            flip: false,
            xscale: 0.4,
            yscale: 0.4,
            hcenter: false,
            vcenter,
            text: ".tran 1n\r\n\n.save all\n".into(),
        };
        let at = |s: Shape| -> Vec<(String, f64)> {
            prims(&[s], &CAM, 800.0, 600.0, &C, None)
                .iter()
                .filter_map(|p| match p {
                    Prim::Text { y, text, .. } => Some((text.clone(), *y)),
                    _ => None,
                })
                .collect()
        };
        let step = 65.0 * 0.4 * CAM.scale;
        let top = at(t(100.0, false));
        assert_eq!(
            top.iter().map(|p| p.0.as_str()).collect::<Vec<_>>(),
            [".tran 1n", ".save all"]
        );
        assert!((top[1].1 - top[0].1 - 2.0 * step).abs() < 1e-9, "{top:?}");
        let mid = at(t(100.0, true));
        assert!(((mid[0].1 + mid[1].1) / 2.0 - CAM.pt(0.0, 100.0).1).abs() < 1e-9);
        // 起寫點在畫面上面外面，第三行還看得到
        let cut = at(t(-CAM.oy / CAM.scale - 2.0 * step / CAM.scale, false));
        assert_eq!(cut.len(), 1, "{cut:?}");
        assert_eq!(cut[0].0, ".save all");
    }

    // mutation：直字又拆成一字一行、三欄的閱讀順序排反、rot 3 往下長、不相干的兩個字被併成一組 → 紅
    #[test]
    fn vertical_text_reads_sideways() {
        let t = |rot, x, text: &str| Shape::Text {
            layer: TEXT_LAYER,
            x,
            y: 100.0,
            rot,
            flip: false,
            xscale: 0.2,
            yscale: 0.2,
            hcenter: false,
            vcenter: false,
            text: text.into(),
        };
        let at = |shapes: &[Shape]| -> Vec<(String, f64, f64)> {
            prims(shapes, &CAM, 800.0, 600.0, &C, None)
                .iter()
                .filter_map(|p| match p {
                    Prim::Text { x, y, text, .. } => Some((text.clone(), *x, *y)),
                    _ => None,
                })
                .collect()
        };
        let (ax, ay) = CAM.pt(50.0, 100.0);
        // rot 1：最右邊那欄是第一行
        let r1 = at(&[t(1, 62.5, "R1"), t(1, 50.0, "5k"), t(1, 37.5, "m=1")]);
        assert_eq!(r1.len(), 3, "整串寫、不拆字");
        assert!(r1.iter().all(|p| p.1 == ax && p.2 > ay), "{r1:?}");
        assert!(r1[0].2 < r1[1].2 && r1[1].2 < r1[2].2, "{r1:?}");
        // rot 3：最左邊那欄是第一行，整組寫在起寫點上面
        let r3 = at(&[t(3, 37.5, "R1"), t(3, 50.0, "5k"), t(3, 62.5, "m=1")]);
        assert!(r3[0].2 < r3[1].2 && r3[2].2 <= ay, "{r3:?}");
        // 隔很遠的兩個不是一組：各自在自己的位置
        let far = at(&[t(1, 0.0, "a"), t(1, 300.0, "b")]);
        assert_eq!(far[0].2, far[1].2);
        assert_eq!(
            (far[0].1, far[1].1),
            (CAM.pt(0.0, 0.0).0, CAM.pt(300.0, 0.0).0)
        );
    }

    // mutation：字太小還畫、置中沒對、選中的外框沒畫 → 紅
    #[test]
    fn text_size_center_and_selection() {
        let t = |ys: f64, hc: bool| Shape::Text {
            layer: TEXT_LAYER,
            x: 0.0,
            y: 0.0,
            rot: 0,
            flip: false,
            xscale: ys,
            yscale: ys,
            hcenter: hc,
            vcenter: false,
            text: "M1".into(),
        };
        let ps = prims(
            &[t(0.4, true), t(0.001, false)],
            &CAM,
            400.0,
            300.0,
            &C,
            Some((0.0, 0.0, 10.0, 10.0)),
        );
        let texts: Vec<_> = ps
            .iter()
            .filter_map(|p| match p {
                Prim::Text { align, .. } => Some(*align),
                _ => None,
            })
            .collect();
        assert_eq!(texts, vec![TextAlign::Center], "太小的字不畫");
        assert!(ps
            .iter()
            .any(|p| matches!(p, Prim::Stroke { dash, .. } if !dash.is_empty())));
    }

    // mutation：負的、非有限的 sweep／半徑沒擋 → 桌面切出幾百萬段
    #[test]
    fn bad_arcs_are_dropped() {
        let arc = |r: f64, start: f64, sweep: f64| Shape::Arc {
            layer: SYM_LAYER,
            cx: 0.0,
            cy: 0.0,
            r,
            start,
            sweep,
            fill: Fill::None,
        };
        for a in [
            arc(10.0, 0.0, -90.0),
            arc(10.0, 0.0, f64::NAN),
            arc(10.0, f64::INFINITY, 90.0),
            arc(0.0, 0.0, 90.0),
            arc(-3.0, 0.0, 90.0),
            arc(10.0, 0.0, 0.0),
        ] {
            assert!(
                prims(std::slice::from_ref(&a), &CAM, 400.0, 300.0, &C, None).is_empty(),
                "{a:?}"
            );
        }
        // sweep 超過 360 夾成整圈
        let ps = prims(&[arc(10.0, 0.0, 1e9)], &CAM, 400.0, 300.0, &C, None);
        match strokes(&ps, "#0000cc")[0][1] {
            PathOp::Arc(_, _, _, a0, a1, _) => {
                assert!(((a0 - a1).abs() - std::f64::consts::TAU).abs() < 1e-9)
            }
            _ => panic!(),
        }
    }

    #[test]
    fn degenerate_input_does_not_panic() {
        let shapes = vec![
            Shape::Poly {
                layer: 4,
                pts: vec![],
                fill: Fill::Full,
            },
            Shape::Poly {
                layer: 4,
                pts: vec![(f64::NAN, 0.0), (1.0, 1.0)],
                fill: Fill::None,
            },
            Shape::Arc {
                layer: 4,
                cx: 0.0,
                cy: 0.0,
                r: f64::INFINITY,
                start: 0.0,
                sweep: 90.0,
                fill: Fill::None,
            },
            Shape::Text {
                layer: 3,
                x: 0.0,
                y: 0.0,
                rot: 0,
                flip: false,
                xscale: 1.0,
                yscale: f64::NAN,
                hcenter: false,
                vcenter: false,
                text: "x".into(),
            },
        ];
        let _ = prims(&shapes, &CAM, 10.0, 10.0, &C, None);
    }
}
