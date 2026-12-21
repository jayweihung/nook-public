//! 電路圖（#680 7e，xschem .sch）：core 展開好的導線、線、方框、圓弧、多邊形、文字，照 Camera 畫成 qt-chart 的 Prim（CSS 像素、pr=1）。
//! 座標是整張圖的座標、y 朝下；螢幕 = 圖 × scale + (ox, oy)。顏色照 xschem 預設：導線、符號、腳位、文字各一色。
//! 型別跟 core 的 sch.rs 欄位一樣（不互相依賴，桌面那邊 map）。同一類的線合成一條路徑；畫面外的、小到看不見的圖元不畫。
//! 字高照 xschem.h：FONTHEIGHT（基線上 40）× yscale × 縮放；沒置中的字 (x, y) 是字框上緣，基線在下面一個 FONTHEIGHT。
//! 已知限制（shortcut）：Prim::Text 不能旋轉，rot 1／3 的字改一字一行直排（字仍是正的）；字寬照系統字型、不是 xschem 的向量字，跟 xschem 的字寬會有出入。
use qt_chart::render::text::make_font;
use qt_chart::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};

pub const WIRE_LAYER: u8 = 1;
pub const TEXT_LAYER: u8 = 3;
pub const SYM_LAYER: u8 = 4;
pub const PIN_LAYER: u8 = 5;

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

impl Camera {
    fn pt(&self, x: f64, y: f64) -> (f64, f64) {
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
        TEXT_LAYER => c.text,
        SYM_LAYER => c.symbol,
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
    for sh in shapes {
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
                flip: _,
                xscale: _,
                yscale,
                hcenter,
                vcenter,
                text,
            } => {
                let asc = FONTHEIGHT * yscale * s;
                let px = (asc / CAP).min(MAX_TEXT_PX);
                let (sx, sy) = cam.pt(*x, *y);
                if !px.is_finite()
                    || px < MIN_TEXT_PX
                    || (!matches!(rot, 1 | 3) && clip.out(sx, sy - px, sx, sy + px))
                    || text.is_empty()
                {
                    continue;
                }
                // shortcut: Prim::Text 不能旋轉（gpui 字是 atlas 字形），垂直字（rot 1／3）改一個字一行直排、
                // 字仍是正的；組合字元會被拆成兩行。qt-chart 能轉字再換掉。
                // 位置照 xschem 的 text_bbox：rot 1 從原點往下長、字在原點左邊；rot 3 往上長、字尾在原點、
                // 字在原點右邊。hcenter 沿字串方向置中、vcenter 字欄對齊原點。放反會壓到元件和隔壁的字。
                if matches!(rot, 1 | 3) {
                    let chars: Vec<char> = text.chars().collect();
                    let step = px * 1.1;
                    let len = step * chars.len() as f64;
                    let top = match (*hcenter, *rot) {
                        (true, _) => sy - len / 2.0,
                        (false, 1) => sy,
                        _ => sy - len,
                    };
                    let half = asc.min(px * CAP) / 2.0;
                    let col = match (*vcenter, *rot) {
                        (true, _) => sx,
                        (false, 1) => sx - half,
                        _ => sx + half,
                    };
                    if clip.out(col - px, top, col + px, top + len) {
                        continue;
                    }
                    for (i, ch) in chars.iter().enumerate() {
                        over.push(Prim::Text {
                            text: ch.to_string(),
                            x: col,
                            y: top + step * (i as f64 + 0.8),
                            font: font(px),
                            color: css(layer_color(*layer, c)),
                            align: TextAlign::Center,
                            baseline: TextBaseline::Alphabetic,
                        });
                    }
                    continue;
                }
                over.push(Prim::Text {
                    text: text.clone(),
                    x: sx,
                    // 沒置中：(x, y) 是字框上緣，Prim 沒有 top 基線，往下推一個字高當字基線
                    y: if *vcenter { sy } else { sy + asc.min(px * CAP) },
                    font: font(px),
                    color: css(layer_color(*layer, c)),
                    align: if *hcenter {
                        TextAlign::Center
                    } else {
                        TextAlign::Left
                    },
                    baseline: if *vcenter {
                        TextBaseline::Middle
                    } else {
                        TextBaseline::Alphabetic
                    },
                });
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

    fn strokes<'a>(ps: &'a [Prim], color: &str) -> Vec<&'a Vec<PathOp>> {
        ps.iter()
            .filter_map(|p| match p {
                Prim::Stroke { path, color: c, .. } if c == color => Some(path),
                _ => None,
            })
            .collect()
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

    // mutation：rot 1／3 仍畫成水平一整串、方向放反（rot 1 要往下、在原點左邊；rot 3 往上、在右邊）→ 紅
    #[test]
    fn vertical_text_stacks() {
        let t = |rot| Shape::Text {
            layer: TEXT_LAYER,
            x: 0.0,
            y: 100.0,
            rot,
            flip: false,
            xscale: 0.4,
            yscale: 0.4,
            hcenter: false,
            vcenter: false,
            text: "AB".into(),
        };
        let at = |rot| -> Vec<(f64, f64)> {
            prims(&[t(rot)], &CAM, 400.0, 300.0, &C, None)
                .iter()
                .filter_map(|p| match p {
                    Prim::Text { x, y, text, .. } if text.len() == 1 => Some((*x, *y)),
                    _ => None,
                })
                .collect()
        };
        let (r1, r3) = (at(1), at(3));
        let (ax, ay) = CAM.pt(0.0, 100.0);
        assert_eq!((r1.len(), r3.len()), (2, 2), "一字一行");
        assert!(r1[0].1 < r1[1].1 && r3[0].1 < r3[1].1, "字頭在上");
        // 字基線在字框下緣附近，第一個字的基線仍在原點下面
        assert!(r1[0].1 > ay && r3[1].1 <= ay, "rot 1 往下長、rot 3 往上長");
        assert!(
            r1[0].0 < ax && r3[0].0 > ax,
            "rot 1 在原點左邊、rot 3 在右邊"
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
