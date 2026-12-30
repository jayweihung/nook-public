//! 虛擬實驗桌（#1452）的畫法：麵包板、插著的零件、桌上的電池和電表、線。
//! 放哪裡、點到什麼、讀數和警告都在 `nook_core::lab`；這裡只照它畫，電腦、手機同一份。
//! 開關通斷、LED 極性、電容正負除了顏色也看形狀和字。
use std::f64::consts::{PI, TAU};

use nook_core::lab::{desk_at, si, Hole, Lab, Part, Pick, Place, Spot, Tint, Tool, COLS};
use qt_chart::render::text::{make_font, TextMeasurer};
use qt_chart::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};

use crate::wave::{css, mix, WaveColors};

const RED: u32 = 0xe5484d;
const BLUE: u32 = 0x3b82f6;
const METAL: u32 = 0xa8b0ba;
const DARK: u32 = 0x1c1f24;
const LIGHT: u32 = 0xf4f5f7;
/// 色環 0–9
const BANDS: [u32; 10] = [
    0x17181a, 0x7a4a24, 0xd8343a, 0xe8791e, 0xe6c619, 0x2e9e57, 0x2f6fd6, 0x8a4fc4, 0x8b9096,
    0xf2f3f5,
];
const GOLD: u32 = 0xc9a227;
const SILVER: u32 = 0xc4c9d0;
/// 線：照順序換的四色
const OTHER: [u32; 4] = [0x30a46c, 0xe6a700, 0x3b82f6, 0xb45fd0];

/// 桌子 → 畫面：x_px = (x - cam.x) * cam.k
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub x: f64,
    pub y: f64,
    pub k: f64,
}

impl Camera {
    /// 照寬放滿；高 = bounds 的高 × k
    pub fn fit(bounds: [f64; 4], w: f64) -> Camera {
        Camera {
            x: bounds[0],
            y: bounds[1],
            k: w.max(1.0) / (bounds[2] - bounds[0]).max(1.0),
        }
    }

    fn at(&self, p: (f64, f64)) -> (f64, f64) {
        ((p.0 - self.x) * self.k, (p.1 - self.y) * self.k)
    }
}

/// 阻值的色環（不含誤差環）：兩位有效就兩個數字加倍率，三位的三個加倍率
fn bands(ohm: f64) -> Vec<u32> {
    if !(ohm.is_finite() && ohm >= 0.1) {
        return vec![];
    }
    // 三位有效
    let mut exp = ohm.log10().floor() as i32 - 2;
    let mut n = (ohm / 10f64.powi(exp)).round() as u32;
    if n >= 1000 {
        n /= 10;
        exp += 1;
    }
    let mut digits = vec![n / 100, n / 10 % 10, n % 10];
    if digits[2] == 0 {
        digits.pop();
        exp += 1;
    }
    let mult = match exp {
        -1 => GOLD,
        -2 => SILVER,
        e @ 0..=9 => BANDS[e as usize],
        _ => return vec![],
    };
    let mut out: Vec<u32> = digits.iter().map(|d| BANDS[*d as usize]).collect();
    out.push(mult);
    out
}

struct Pen<'a> {
    cam: Camera,
    c: &'a WaveColors,
    out: Vec<Prim>,
    /// 零件的名字、正負：線畫完才貼上去，不被線蓋掉
    tags: Vec<Prim>,
    m: &'a dyn TextMeasurer,
}

impl Pen<'_> {
    fn k(&self) -> f64 {
        self.cam.k
    }

    fn path(&self, pts: &[(f64, f64)]) -> Vec<PathOp> {
        pts.iter()
            .enumerate()
            .map(|(i, &p)| {
                let (x, y) = self.cam.at(p);
                if i == 0 {
                    PathOp::MoveTo(x, y)
                } else {
                    PathOp::LineTo(x, y)
                }
            })
            .collect()
    }

    fn fill(&mut self, pts: &[(f64, f64)], color: u32) {
        let mut path = self.path(pts);
        path.push(PathOp::Close);
        self.out.push(Prim::Fill {
            path,
            color: css(color),
        });
    }

    /// `w` 是格
    fn line(&mut self, pts: &[(f64, f64)], color: u32, w: f64, dash: Vec<f64>) {
        self.out.push(Prim::Stroke {
            path: self.path(pts),
            color: css(color),
            width: (w * self.k()).max(1.0),
            dash,
            cap: LineCap::Round,
        });
    }

    /// 圓角矩形（格）
    fn round(&mut self, l: f64, t: f64, w: f64, h: f64, r: f64, color: u32) {
        let ((x, y), k) = (self.cam.at((l, t)), self.k());
        self.out.push(Prim::Fill {
            path: vec![PathOp::RoundRect(x, y, w * k, h * k, [r * k; 4])],
            color: css(color),
        });
    }

    fn frame(&mut self, l: f64, t: f64, w: f64, h: f64, color: u32) {
        let pts = [(l, t), (l + w, t), (l + w, t + h), (l, t + h), (l, t)];
        self.line(&pts, color, 0.14, vec![4.0, 3.0]);
    }

    fn dot(&mut self, p: (f64, f64), r: f64, color: u32) {
        let ((x, y), r) = (self.cam.at(p), r * self.k());
        self.out.push(Prim::Fill {
            path: vec![PathOp::Arc(x, y, r, 0.0, TAU, false)],
            color: css(color),
        });
    }

    fn ring(&mut self, p: (f64, f64), r: f64, color: u32, w: f64) {
        let ((x, y), k) = (self.cam.at(p), self.k());
        self.out.push(Prim::Stroke {
            path: vec![PathOp::Arc(x, y, r * k, 0.0, TAU, false)],
            color: css(color),
            width: (w * k).max(1.0),
            dash: vec![],
            cap: LineCap::Butt,
        });
    }

    /// `px` 是字高（畫面像素）；字在 p 正中
    fn text(&mut self, s: impl Into<String>, p: (f64, f64), px: f64, color: u32) {
        let (x, y) = self.cam.at(p);
        self.out.push(Prim::Text {
            text: s.into(),
            x,
            y,
            font: make_font(px, "sans-serif", None),
            color: css(color),
            align: TextAlign::Center,
            baseline: TextBaseline::Middle,
        });
    }

    fn small(&self) -> f64 {
        (self.k() * 0.75).clamp(9.0, 14.0)
    }

    fn tag(&mut self, s: impl Into<String>, p: (f64, f64), color: u32) {
        let (s, px) = (s.into(), self.small());
        // 名字墊一塊底色：線從後面過也讀得到。單一個正負號不墊
        if s.chars().count() > 1 {
            let wide = self.m.measure(&s, &make_font(px, "sans-serif", None)).width / self.k();
            let high = px * 1.15 / self.k();
            let under = self.board_color();
            self.round(
                p.0 - wide / 2.0 - 0.1,
                p.1 - high / 2.0,
                wide + 0.2,
                high,
                0.15,
                under,
            );
            self.tags.extend(self.out.pop());
        }
        self.text(s, p, px, color);
        self.tags.extend(self.out.pop());
    }

    /// 手機那麼窄只寫代號，值在點零件看的那裡
    fn label(&self, id: &str, value: String) -> String {
        if self.k() < 18.0 {
            id.to_owned()
        } else {
            format!("{id} {value}")
        }
    }

    /// 字放不進 `room` 格就縮小
    fn fit(&self, s: &str, px: f64, room: f64) -> f64 {
        let wide = self.m.measure(s, &make_font(px, "sans-serif", None)).width;
        px * (room * self.k() / wide.max(1.0)).min(1.0)
    }

    fn board_color(&self) -> u32 {
        mix(self.c.c.bg, self.c.c.fg, 0.1)
    }

    fn board(&mut self) {
        let (fg, muted) = (self.c.c.fg, self.c.c.muted);
        let body = self.board_color();
        self.round(-0.3, -1.1, 31.6, 19.1, 0.6, body);
        // 中間的溝
        self.round(0.3, 8.0, 30.4, 1.0, 0.2, mix(body, self.c.c.bg, 0.7));
        let end = f64::from(COLS) + 0.4;
        for (y, color, mark) in [
            (-0.55, RED, "＋"),
            (1.55, BLUE, "−"),
            (15.45, RED, "＋"),
            (17.55, BLUE, "−"),
        ] {
            self.line(&[(0.6, y), (end, y)], color, 0.12, vec![]);
            self.text(mark, (0.1, y), self.small(), color);
        }
        let hole = mix(body, fg, 0.55);
        let side = 0.36;
        for h in Hole::all() {
            let (x, y) = h.at();
            self.round(x - side / 2.0, y - side / 2.0, side, side, 0.08, hole);
        }
        for col in (1..=COLS).filter(|c| *c == 1 || c % 5 == 0) {
            for y in [2.1, 14.9] {
                self.text(col.to_string(), (f64::from(col), y), self.small(), muted);
            }
        }
        for (i, letter) in ('a'..='j').enumerate() {
            let y = Hole {
                row: i as u8 + 2,
                col: 1,
            }
            .at()
            .1;
            self.text(letter.to_string(), (0.2, y), self.small(), muted);
        }
    }

    /// 跟 `h` 通在一起的孔淡淡亮起來
    fn strip(&mut self, h: Hole) {
        let rail = matches!(h.row, 0 | 1 | 12 | 13);
        let half = |r: u8| r <= 6;
        let color = mix(self.board_color(), self.c.c.accent, 0.55);
        for o in Hole::all().filter(|o| {
            if rail {
                o.row == h.row
            } else {
                o.col == h.col && (2..=11).contains(&o.row) && half(o.row) == half(h.row)
            }
        }) {
            let (x, y) = o.at();
            self.round(x - 0.3, y - 0.3, 0.6, 0.6, 0.15, color);
        }
    }

    fn warn(&mut self, p: (f64, f64)) {
        let (x, y) = p;
        self.fill(
            &[(x, y - 0.9), (x + 0.9, y + 0.6), (x - 0.9, y + 0.6)],
            self.c.z,
        );
        let px = (self.k() * 1.0).clamp(9.0, 18.0);
        self.text("!", (x, y + 0.05), px, DARK);
    }

    /// LED 的光暈；所有零件之前畫，才不會蓋住旁邊的腳。用圈，孔才看得到
    fn halo(&mut self, mid: (f64, f64), glow: f64) {
        if glow > 0.02 {
            let body = self.board_color();
            for (r, t) in [(1.0, 0.75), (1.3, 0.45), (1.6, 0.22)] {
                self.ring(mid, r, mix(body, 0xff5c57, t * glow), 0.3);
            }
        }
    }

    /// 插在板子上的零件
    fn on_board(&mut self, lab: &Lab, p: &Part, a: (f64, f64), b: (f64, f64)) {
        let len = (b.0 - a.0).hypot(b.1 - a.1).max(0.001);
        let u = ((b.0 - a.0) / len, (b.1 - a.1) / len);
        let n = (-u.1, u.0);
        let mid = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
        // 沿著零件走 s 格、往旁邊 t 格
        let at = |s: f64, t: f64| (mid.0 + u.0 * s + n.0 * t, mid.1 + u.1 * s + n.1 * t);
        let quad = |from: f64, to: f64, half: f64| {
            [at(from, -half), at(to, -half), at(to, half), at(from, half)]
        };
        self.line(&[a, b], METAL, 0.16, vec![]);
        for end in [a, b] {
            self.dot(end, 0.24, METAL);
        }
        let fg = self.c.c.fg;
        // 名字寫在零件上方（直插的寫在右邊）
        let up = if n.1 > 0.0 { -1.0 } else { 1.0 };
        let mut tag = at(0.0, up * 1.35);
        match p.kind.as_str() {
            "resistor" => {
                let half = (len / 2.0 - 0.35).clamp(0.6, 1.4);
                self.fill(&quad(-half, half, 0.45), 0xd9c39a);
                let ohm = p.set.get("ohm").copied().unwrap_or(0.0);
                let colors = bands(ohm);
                let step = half * 1.3 / 4.0;
                for (i, color) in colors.iter().enumerate() {
                    let s = -half * 0.8 + step * i as f64;
                    self.fill(&quad(s, s + step * 0.55, 0.45), *color);
                }
                // 誤差環固定金色，離其他環遠一點
                self.fill(&quad(half * 0.65, half * 0.65 + step * 0.55, 0.45), GOLD);
                self.tag(self.label(&p.id, si(ohm, "Ω")), tag, fg);
                return;
            }
            "switch" => {
                let half = (len / 2.0 - 0.3).clamp(0.7, 1.3);
                self.fill(&quad(-half, half, 0.6), 0x565d68);
                self.fill(&quad(-half * 0.75, half * 0.75, 0.18), DARK);
                let on = p.on();
                let c = if on { half * 0.42 } else { -half * 0.42 };
                let knob = if on { self.c.c.accent } else { LIGHT };
                self.fill(&quad(c - half * 0.33, c + half * 0.33, 0.5), knob);
                let word = if on { "通" } else { "斷" };
                self.tag(format!("{} {word}", p.id), tag, fg);
                return;
            }
            "led_red" => {
                let glow = lab.glow(&p.id);
                // 陰極那側削平
                let k_side = u.1.atan2(u.0);
                let (x, y) = self.cam.at(mid);
                let color = mix(0x6a2a30, 0xff5c57, glow);
                self.out.push(Prim::Fill {
                    path: vec![
                        PathOp::Arc(
                            x,
                            y,
                            0.75 * self.k(),
                            k_side + 0.65,
                            k_side + TAU - 0.65,
                            false,
                        ),
                        PathOp::Close,
                    ],
                    color: css(color),
                });
                if glow > 0.02 {
                    self.dot(mid, 0.28, mix(color, LIGHT, glow * 0.8));
                }
                self.tag("＋", at(-1.15, up * 0.55), fg);
                tag = at(0.0, up * 1.75);
            }
            "capacitor" => {
                self.dot(mid, 0.9, 0x2f4a7a);
                // 負極那側的白條
                let neg = u.1.atan2(u.0);
                let (x, y) = self.cam.at(mid);
                self.out.push(Prim::Fill {
                    path: vec![
                        PathOp::Arc(x, y, 0.9 * self.k(), neg - 1.0, neg + 1.0, false),
                        PathOp::Close,
                    ],
                    color: css(LIGHT),
                });
                self.tag("−", at(0.68, 0.0), DARK);
                self.tag("＋", at(-0.4, 0.0), LIGHT);
                tag = at(0.0, up * 1.6);
                let uf = p.set.get("uf").copied().unwrap_or(0.0);
                self.tag(self.label(&p.id, si(uf * 1e-6, "F")), tag, fg);
                return;
            }
            _ => self.fill(&quad(-0.8, 0.8, 0.5), METAL),
        }
        self.tag(p.id.clone(), tag, fg);
    }

    /// 桌上的電池、電表
    fn on_desk(&mut self, lab: &Lab, p: &Part, slot: usize) {
        use nook_core::lab::{DESK_H, DESK_W};
        let (l, t) = desk_at(slot);
        let fg = self.c.c.fg;
        let meter = matches!(p.kind.as_str(), "voltmeter" | "ammeter");
        let body = match p.kind.as_str() {
            "battery" => mix(self.c.c.bg, self.c.z, 0.28),
            _ => self.board_color(),
        };
        self.round(l, t, DESK_W, DESK_H, 0.6, body);
        let px = (self.k() * 0.9).clamp(9.0, 15.0);
        let big = (self.k() * 1.7).clamp(13.0, 34.0);
        let mid = l + DESK_W / 2.0;
        if meter {
            self.round(l + 0.8, t + 2.9, DESK_W - 1.6, 2.4, 0.3, 0xc5d6c2);
            let read = lab.read(&p.id);
            let px_read = self.fit(&read, big, DESK_W - 2.4);
            self.text(read, (mid, t + 4.1), px_read, DARK);
            let mode = if p.kind == "voltmeter" {
                "V 檔"
            } else {
                "A 檔"
            };
            self.text(format!("{} {mode}", p.id), (mid, t + 6.2), px, fg);
        } else {
            let v = p.set.get("v").copied().unwrap_or(0.0);
            self.text(si(v, "V"), (mid, t + 3.9), big, fg);
            self.text(lab.title(p), (mid, t + 6.0), px, fg);
        }
        let pins = lab
            .kind(&p.kind)
            .map(|k| k.pins.clone())
            .unwrap_or_default();
        for (i, color) in [RED, DARK].into_iter().enumerate() {
            let at = p.pin_at(i);
            self.dot(at, 0.55, color);
            self.ring(at, 0.55, mix(body, fg, 0.75), 0.1);
            self.dot(at, 0.18, METAL);
            let name = pins.get(i).map_or("", |s| s);
            let name = match name {
                "+" => "＋",
                "-" => "−",
                other => other,
            };
            self.text(name, (at.0, at.1 + 1.1), px, fg);
        }
    }

    fn wire(&mut self, a: (f64, f64), b: (f64, f64), tint: Tint, picked: bool) {
        let d = (b.0 - a.0).hypot(b.1 - a.1);
        let (mut nx, mut ny) = if d == 0.0 {
            (0.0, -1.0)
        } else {
            (-(b.1 - a.1) / d, (b.0 - a.0) / d)
        };
        // 一律往上（直的往右）彎
        if ny > 1e-9 || (ny.abs() <= 1e-9 && nx < 0.0) {
            (nx, ny) = (-nx, -ny);
        }
        // 彎得不多（線中間最多離直線 0.3 格）：點線是照直線算的
        let lift = (d * 0.12).min(0.6);
        let c = ((a.0 + b.0) / 2.0 + nx * lift, (a.1 + b.1) / 2.0 + ny * lift);
        let pts: Vec<_> = (0..=16)
            .map(|i| {
                let t = f64::from(i) / 16.0;
                let s = 1.0 - t;
                (
                    s * s * a.0 + 2.0 * s * t * c.0 + t * t * b.0,
                    s * s * a.1 + 2.0 * s * t * c.1 + t * t * b.1,
                )
            })
            .collect();
        let color = match tint {
            Tint::Plus => RED,
            Tint::Minus => DARK,
            Tint::Other(i) => OTHER[usize::from(i) % OTHER.len()],
        };
        if picked {
            self.line(&pts, self.c.c.accent, 0.6, vec![]);
        }
        // 外框：深色底看得到黑線
        self.line(&pts, mix(self.c.c.bg, self.c.c.fg, 0.6), 0.34, vec![]);
        self.line(&pts, color, 0.22, vec![]);
        for end in [a, b] {
            self.dot(end, 0.27, color);
        }
    }
}

pub fn prims(
    lab: &Lab,
    cam: &Camera,
    w: f64,
    h: f64,
    c: &WaveColors,
    m: &dyn TextMeasurer,
) -> Vec<Prim> {
    if !(w >= 1.0 && h >= 1.0 && cam.k.is_finite() && cam.k > 0.0) {
        return vec![];
    }
    let mut pen = Pen {
        cam: *cam,
        c,
        out: vec![Prim::Rect {
            x: 0.0,
            y: 0.0,
            w,
            h,
            color: css(c.c.bg),
        }],
        tags: vec![],
        m,
    };
    pen.board();
    // 手上拿著的起點
    let from = match &lab.tool {
        Tool::Wire(s) => Some(s.clone()),
        Tool::Place(_, Some(h)) => Some(Spot::Hole(*h)),
        _ => None,
    };
    if let Some(Spot::Hole(h)) = from {
        pen.strip(h);
    }
    for p in &lab.parts {
        if let (Place::Board([a, b]), "led_red") = (&p.place, p.kind.as_str()) {
            let (a, b) = (a.at(), b.at());
            pen.halo(((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0), lab.glow(&p.id));
        }
    }
    for p in &lab.parts {
        match &p.place {
            Place::Board([a, b]) => pen.on_board(lab, p, a.at(), b.at()),
            Place::Desk(n) => pen.on_desk(lab, p, *n),
        }
    }
    for (i, wire) in lab.wires.iter().enumerate() {
        if let (Some(a), Some(b)) = (lab.spot_at(&wire.a), lab.spot_at(&wire.b)) {
            let picked = lab.pick == Some(Pick::Wire(i));
            pen.wire(a, b, wire.tint, picked);
        }
    }
    pen.out.append(&mut pen.tags);
    let faulty = lab.fault.as_ref().map(|f| f.part.as_str());
    for p in &lab.parts {
        let picked = matches!(&lab.pick, Some(Pick::Part(id)) if *id == p.id);
        let bad = lab.warn(&p.id).is_some() || faulty == Some(p.id.as_str());
        let (l, t, wide, high) = match &p.place {
            Place::Board([a, b]) => {
                let (a, b) = (a.at(), b.at());
                (
                    a.0.min(b.0) - 0.8,
                    a.1.min(b.1) - 0.8,
                    (a.0 - b.0).abs() + 1.6,
                    (a.1 - b.1).abs() + 1.6,
                )
            }
            Place::Desk(n) => {
                let (l, t) = desk_at(*n);
                (l, t, nook_core::lab::DESK_W, nook_core::lab::DESK_H)
            }
        };
        if picked {
            pen.frame(l, t, wide, high, c.c.accent);
        }
        if bad {
            // 板子上的掛在零件下面（上面是名字）
            pen.warn(match p.place {
                Place::Board(_) => (l + wide / 2.0, t + high + 0.3),
                Place::Desk(_) => (l + wide - 1.0, t + high - 0.9),
            });
        }
    }
    if let Some(p) = from.as_ref().and_then(|s| lab.spot_at(s)) {
        pen.ring(p, 0.6, c.c.accent, 0.18);
        pen.ring(p, 0.6 + 0.3 * PI / 4.0, c.c.accent, 0.06);
    }
    pen.out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chip_theme::WAVE;
    use nook_core::lab::{sample_table, Reply};
    use serde_json::json;

    struct Em;
    impl TextMeasurer for Em {
        fn measure(&self, s: &str, font: &str) -> qt_chart::render::text::TextMetrics {
            let px = font
                .split_whitespace()
                .find_map(|w| w.strip_suffix("px")?.parse::<f64>().ok())
                .unwrap_or(10.0);
            qt_chart::render::text::TextMetrics {
                width: s.chars().count() as f64 * px * 0.65,
                ascent: 8.0,
                descent: 3.0,
            }
        }
    }

    fn words(lab: &Lab) -> Vec<String> {
        draw(lab, 400.0)
            .into_iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect()
    }

    fn draw(lab: &Lab, w: f64) -> Vec<Prim> {
        let b = lab.bounds();
        let cam = Camera::fit(b, w);
        prims(lab, &cam, w, (b[3] - b[1]) * cam.k, &WAVE, &Em)
    }

    fn colors(lab: &Lab) -> Vec<String> {
        draw(lab, 400.0)
            .into_iter()
            .filter_map(|p| match p {
                Prim::Fill { color, .. } => Some(color),
                _ => None,
            })
            .collect()
    }

    fn all_parts() -> Lab {
        let mut l = Lab::first(sample_table());
        l.take("voltmeter");
        l.take("ammeter");
        l.take("capacitor");
        let h = |row, col| Hole { row, col };
        let mut at = |p: (f64, f64)| {
            l.tap(p.0, p.1, 0.4);
        };
        at(h(9, 20).at());
        at(h(9, 23).at());
        l
    }

    #[test]
    fn 色環照阻值() {
        let names = |v: f64| bands(v);
        let n = |i: &[usize]| i.iter().map(|&i| BANDS[i]).collect::<Vec<_>>();
        assert_eq!(names(330.0), n(&[3, 3, 1]), "橙橙棕");
        assert_eq!(names(4700.0), n(&[4, 7, 2]));
        assert_eq!(names(4990.0), n(&[4, 9, 9, 1]), "三位有效是五環");
        assert_eq!(names(1.0), vec![BANDS[1], BANDS[0], GOLD]);
        assert_eq!(names(0.1), vec![BANDS[1], BANDS[0], SILVER]);
        assert!(names(0.0).is_empty() && names(f64::NAN).is_empty());
    }

    // mutation：開關只換顏色、LED 不看電流、電表不寫讀數、警告不畫 → 這裡會紅
    #[test]
    fn 狀態看得出來() {
        let mut l = all_parts();
        assert!(l.part("C1").is_some(), "電容要放得上去");
        for w in ["S1 斷", "9 V", "---", "R1", "C1"] {
            assert!(words(&l).iter().any(|s| s == w), "缺 {w}：{:?}", words(&l));
        }
        // 寬的地方值直接寫在零件上
        let wide = format!("{:?}", draw(&l, 900.0));
        assert!(wide.contains("R1 330 Ω") && wide.contains("C1 100 µF"));
        let dark = colors(&l);
        let (rev, _) = l.ask().unwrap();
        let reply: Reply = serde_json::from_value(json!({
            "now": {"D1": {"v": 2.0, "i": 0.02}},
            "reads": {"V1": {"value": 2.05, "unit": "V"}},
            "warnings": [{"part": "R1", "code": "too_hot", "value": 1.0, "limit": 0.25, "unit": "W"}]
        }))
        .unwrap();
        l.got(rev, Ok(reply));
        let t = words(&l);
        assert!(t.iter().any(|s| s == "2.05 V") && t.iter().any(|s| s == "!"));
        assert_ne!(dark, colors(&l), "亮的 LED 要變色");
        let (a, b) = (
            l.part("S1").unwrap().pin_at(0),
            l.part("S1").unwrap().pin_at(1),
        );
        l.cancel();
        l.tap((a.0 + b.0) / 2.0, a.1, 0.4);
        assert!(words(&l).iter().any(|s| s == "S1 通"));
    }

    #[test]
    fn 字都在畫面裡_太小不當掉() {
        let l = all_parts();
        let b = l.bounds();
        for w in [400.0, 900.0] {
            let h = (b[3] - b[1]) * Camera::fit(b, w).k;
            for p in draw(&l, w) {
                if let Prim::Text { text, x, y, .. } = p {
                    assert!((0.0..=w).contains(&x) && (0.0..=h).contains(&y), "{text}");
                }
            }
        }
        for w in [0.0, 1.0, 20.0] {
            draw(&l, w);
        }
    }

    /// 看樣子：NOOK_LAB_SVG=<資料夾> cargo test -p nook-draw lab::tests::畫樣張 -- --ignored
    #[test]
    #[ignore]
    fn 畫樣張() {
        use qt_chart::render::svg::{svg, Layer};
        let Some(dir) = std::env::var_os("NOOK_LAB_SVG") else {
            return;
        };
        let mut l = all_parts();
        let (rev, _) = l.ask().unwrap();
        let reply: Reply = serde_json::from_value(json!({
            "now": {"D1": {"v": 2.0, "i": 0.02}},
            "reads": {"V1": {"value": 2.05, "unit": "V"}, "A1": {"value": 0.0209, "unit": "A"}},
            "warnings": [{"part": "R1", "code": "too_hot", "value": 1.0, "limit": 0.25, "unit": "W"}]
        }))
        .unwrap();
        l.got(rev, Ok(reply));
        let light = WaveColors {
            c: crate::stats::Colors {
                bg: 0xfbfaf7,
                fg: 0x22201d,
                muted: 0x77716a,
                line: 0xe4e0d8,
                accent: 0x8a5a2b,
            },
            x: 0xc62828,
            z: 0xe0a800,
        };
        for (name, theme, w) in [("dark-900", &WAVE, 900.0), ("light-400", &light, 400.0)] {
            let b = l.bounds();
            let cam = Camera::fit(b, w);
            let h = (b[3] - b[1]) * cam.k;
            let p = prims(&l, &cam, w, h, theme, &Em);
            let s = svg(
                w,
                h,
                1.0,
                &css(theme.c.bg),
                &[Layer {
                    origin: (0.0, 0.0),
                    clip: (0.0, 0.0, w, h),
                    prims: &p,
                }],
            );
            std::fs::write(
                std::path::Path::new(&dir).join(format!("lab-{name}.svg")),
                s,
            )
            .unwrap();
        }
    }
}
