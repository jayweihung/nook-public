//! 虛擬實驗桌（#1452）的畫法：麵包板、插著的零件、桌上的電池和電表、線。
//! 放哪裡、點到什麼、讀數和警告都在 `nook_core::lab`；這裡只照它畫，電腦、手機同一份。
//! 開關通斷、LED 極性、電容正負除了顏色也看形狀和字。
use std::f64::consts::{PI, TAU};

use nook_core::lab::{
    bands, desk_at, farads, si, Hole, Lab, Part, Pick, Place, Scope, Spot, Tint, Tool, Trace, BAND,
    COLS,
};
use qt_chart::render::text::{make_font, TextMeasurer};
use qt_chart::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};

use crate::stats::Colors;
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
/// 儀器的螢幕底色、兩個通道的顏色（螢幕深淺色版面都是暗的）
const SCREEN: u32 = 0x0f2c36;
const CH1: u32 = 0xf2c230;
const CH2: u32 = 0x45c8f5;
/// 大波形圖的通道顏色：淺色底要深一點才看得到
const CH1_LIGHT: u32 = 0x9a6a00;
const CH2_LIGHT: u32 = 0x0b6fa4;
/// 三隻腳電晶體的外殼
const TO92: u32 = 0x4a515c;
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

fn band(name: &str) -> u32 {
    match BAND.iter().position(|b| b.0 == name) {
        Some(i) => BANDS[i],
        None if name == "gold" => GOLD,
        None => SILVER,
    }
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

    /// 填色再描一圈：黑身的零件在深色板子上也看得到邊
    fn solid(&mut self, pts: &[(f64, f64)], color: u32) {
        self.fill(pts, color);
        let mut around = pts.to_vec();
        around.extend(pts.first());
        self.line(&around, mix(self.c.c.bg, self.c.c.fg, 0.6), 0.08, vec![]);
    }

    /// 三隻腳的零件：兩個俯視的包裝（TO-92、可變電阻），腳名寫在各自的孔上
    fn three(&mut self, lab: &Lab, p: &Part, mid: (f64, f64)) {
        let (x, y) = mid;
        // 轉了半圈（第一支腳在右邊）：平面和指針跟著轉
        let turned = p.pin_at(0).0 > p.pin_at(2).0;
        let pot = p.kind == "pot";
        let letters = if pot {
            // 藍色方盒，上面一個旋鈕；指針轉 270 度
            let top = y - 1.25;
            self.round(x - 1.45, top, 2.9, 2.15, 0.25, 0x2563a8);
            let knob = (x, y - 0.45);
            self.dot(knob, 0.68, LIGHT);
            let pos = p.set.get("pos").copied().unwrap_or(0.5).clamp(0.0, 1.0);
            let a = PI * (0.75 + 1.5 * pos) + if turned { PI } else { 0.0 };
            let tip = (knob.0 + 0.62 * a.cos(), knob.1 + 0.62 * a.sin());
            self.line(&[knob, tip], DARK, 0.2, vec![]);
            (y + 0.55, LIGHT)
        } else {
            // TO-92 從上面看是半圓；平的那面朝自己（下面），轉了半圈朝上
            let (flat, from) = if turned {
                (y - 0.45, 0.0)
            } else {
                (y + 0.45, PI)
            };
            let ((cx, cy), r) = (self.cam.at((x, flat)), 1.5 * self.k());
            let path = vec![
                PathOp::Arc(cx, cy, r, from, from + PI, false),
                PathOp::Close,
            ];
            // 黑色外殼在深色板子上會融進去：殼調亮一階、邊用接近字的亮度
            self.out.push(Prim::Fill {
                path: path.clone(),
                color: css(TO92),
            });
            self.out.push(Prim::Stroke {
                path,
                color: css(mix(self.c.c.bg, self.c.c.fg, 0.85)),
                width: (0.14 * self.k()).max(1.0),
                dash: vec![],
                cap: LineCap::Butt,
            });
            (y, LIGHT)
        };
        // 窄的時候只寫代號
        if self.k() >= 18.0 {
            let pins = lab.kind(&p.kind).map(|k| k.pins.clone());
            for (i, name) in pins.unwrap_or_default().iter().enumerate() {
                self.text(
                    name.clone(),
                    (p.pin_at(i).0, letters.0),
                    self.small(),
                    letters.1,
                );
                self.tags.extend(self.out.pop());
            }
        }
        let value = match p.set.get("ohm") {
            Some(ohm) if pot => self.label(&p.id, si(*ohm, "Ω")),
            _ => p.id.clone(),
        };
        self.tag(value, (x, y - if pot { 1.75 } else { 1.55 }), self.c.c.fg);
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
        if three_legs(p) {
            return self.three(lab, p, mid);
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
                    self.fill(&quad(s, s + step * 0.55, 0.45), band(color));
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
                self.tag(self.label(&p.id, farads(uf)), tag, fg);
                return;
            }
            "diode" | "rectifier" | "zener" => {
                // 整流二極體比較粗；環都在 K 那端（往第二支腳）
                let thick = if p.kind == "rectifier" { 0.55 } else { 0.38 };
                let half = (len / 2.0 - 0.35).clamp(0.6, 1.15);
                let (body, ring) = match p.kind.as_str() {
                    "rectifier" => (DARK, LIGHT),
                    "zener" => (0xe8955a, 0x1e2a78),
                    _ => (0xe8955a, DARK),
                };
                self.solid(&quad(-half, half, thick), body);
                self.fill(&quad(half * 0.4, half * 0.75, thick), ring);
                let vz = p.set.get("vz").copied();
                // 稽納跟一般二極體靠伏數分，窄的也寫
                let name = vz.map_or_else(|| p.id.clone(), |v| format!("{} {}", p.id, si(v, "V")));
                self.tag(name, tag, fg);
                return;
            }
            "inductor" => {
                // 一圈一圈的線圈，外形跟電阻不一樣
                let half = (len / 2.0 - 0.35).clamp(0.6, 1.4);
                let edge = mix(0x9a5b2b, LIGHT, 0.5);
                for i in 0..5 {
                    let s = (half - 0.3) * (f64::from(i) / 2.0 - 1.0);
                    self.dot(at(s, 0.0), 0.52, 0x9a5b2b);
                    self.ring(at(s, 0.0), 0.52, edge, 0.1);
                }
                let mh = p.set.get("mh").copied().unwrap_or(0.0);
                self.tag(self.label(&p.id, si(mh * 1e-3, "H")), tag, fg);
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
        let title_y = t + 6.25;
        if p.kind == "signal" {
            // 左邊一個週期的形狀，右邊頻率、峰對峰
            self.round(l + 0.6, t + 2.6, DESK_W - 1.2, 2.85, 0.3, SCREEN);
            let set = |key: &str| p.set.get(key).copied();
            let shape = set("shape").unwrap_or(0.0).round() as i32;
            // 方波照轉角畫：上升、下降的邊是直的
            let turns: Vec<(f64, f64)> = match shape {
                1 => vec![
                    (0.0, -1.0),
                    (0.0, 1.0),
                    (0.5, 1.0),
                    (0.5, -1.0),
                    (1.0, -1.0),
                    (1.0, 1.0),
                ],
                2 => vec![(0.0, 0.0), (0.25, 1.0), (0.75, -1.0), (1.0, 0.0)],
                _ => (0..=32)
                    .map(|i| f64::from(i) / 32.0)
                    .map(|x| (x, (TAU * x).sin()))
                    .collect(),
            };
            let wave: Vec<_> = (turns.into_iter())
                .map(|(x, y)| (l + 1.1 + x * 2.9, t + 4.02 - y * 0.95))
                .collect();
            self.line(&wave, CH1, 0.16, vec![]);
            let lines = [
                si(set("hz").unwrap_or(0.0), "Hz"),
                format!("{}pp", si(set("vpp").unwrap_or(0.0), "V")),
            ];
            for (line, y) in lines.into_iter().zip([t + 3.35, t + 4.7]) {
                let px = self.fit(&line, px, 3.7);
                self.text(line, (l + 6.25, y), px, 0x8ae6ff);
            }
            self.text(lab.title(p), (mid, title_y), px, fg);
        } else if p.kind == "scope" {
            let (x, y, wide, high) = (l + 0.6, t + 2.6, DESK_W - 1.2, 2.85);
            self.round(x, y, wide, high, 0.2, SCREEN);
            let grid = mix(SCREEN, LIGHT, 0.16);
            for i in 1..10 {
                let at = x + wide * f64::from(i) / 10.0;
                self.line(&[(at, y), (at, y + high)], grid, 0.03, vec![]);
            }
            for i in 1..4 {
                let at = y + high * f64::from(i) / 4.0;
                self.line(&[(x, at), (x + wide, at)], grid, 0.03, vec![]);
            }
            if let Some(s) = lab.scope(&p.id) {
                let v = View::of(s);
                let top = v.volts.iter().fold(0.0f64, |a, &b| a.max(b)) * DIV_Y / 2.0;
                let both = [(&s.ch1, CH1, vec![]), (&s.ch2, CH2, vec![3.0, 2.0])];
                for ((trace, color, dash), _) in both.into_iter().zip(v.off).filter(|x| !x.1) {
                    let pts: Vec<_> = (v.points(&s.t, &trace.v).into_iter())
                        .map(|(tx, value)| {
                            let up =
                                ((value - v.mid) / top.max(f64::MIN_POSITIVE)).clamp(-1.0, 1.0);
                            (x + tx * wide, y + high / 2.0 - up * high / 2.0)
                        })
                        .collect();
                    if pts.len() > 1 {
                        self.line(&pts, color, 0.1, dash);
                    }
                }
            }
            self.text(lab.title(p), (mid, title_y), px, fg);
        } else if p.kind == "supply" {
            // 兩行液晶：電壓、電流；中間一顆旋鈕，跟電池、電表分得開
            self.dot((mid, t + 1.3), 0.75, mix(body, fg, 0.55));
            self.line(&[(mid, t + 1.3), (mid + 0.4, t + 0.8)], body, 0.18, vec![]);
            self.round(l + 0.8, t + 2.55, DESK_W - 1.6, 2.9, 0.3, 0x0f2c36);
            let now = lab.facts(p);
            let set = || si(p.set.get("v").copied().unwrap_or(0.0), "V");
            let lines = [
                now.first().map_or_else(set, |f| f.1.clone()),
                now.get(1).map_or_else(|| "---".into(), |f| f.1.clone()),
            ];
            let line_px = (self.k() * 1.15).clamp(10.0, 24.0);
            for (line, y) in lines.into_iter().zip([t + 3.35, t + 4.65]) {
                let px = self.fit(&line, line_px, DESK_W - 2.2);
                self.text(line, (mid, y), px, 0x8ae6ff);
            }
            self.text(lab.title(p), (mid, t + 6.25), px, fg);
        } else if meter {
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
        let colors: &[u32] = if p.kind == "scope" {
            &[CH1, CH2, DARK]
        } else {
            &[RED, DARK]
        };
        for (i, &color) in colors.iter().enumerate() {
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
            // 儀器的 GND 通大地：接地符號畫在旁邊，看得出跟別台是通的
            if name == "GND" {
                let (x, y) = (at.0 + 1.15, at.1);
                let ink = mix(body, fg, 0.85);
                self.line(
                    &[(at.0 + 0.55, y), (x, y), (x, y + 0.25)],
                    ink,
                    0.12,
                    vec![],
                );
                for (i, half) in [0.45, 0.3, 0.12].into_iter().enumerate() {
                    let y = y + 0.25 + 0.25 * i as f64;
                    self.line(&[(x - half, y), (x + half, y)], ink, 0.12, vec![]);
                }
            }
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

fn three_legs(p: &Part) -> bool {
    matches!(&p.place, Place::Board(l) if l.len() == 3)
}

/// 插板子的零件頭尾兩支腳在哪；放桌上的沒有
fn ends(p: &Part) -> Option<((f64, f64), (f64, f64))> {
    match &p.place {
        Place::Board(l) => Some((l.first()?.at(), l.last()?.at())),
        Place::Desk(_) => None,
    }
}

/// 示波器畫面的格數
const DIV_X: f64 = 10.0;
const DIV_Y: f64 = 8.0;

/// 不小於 `x` 的 1、2、5 × 10ⁿ
fn step125(x: f64) -> f64 {
    let base = 10f64.powf(x.log10().floor());
    let steps = [1.0, 2.0, 5.0, 10.0].into_iter().map(|s| s * base);
    let mut steps = steps.filter(|s| *s >= x * (1.0 - 1e-9));
    steps.next().unwrap_or(x)
}

/// 這次看哪一段、每格幾秒幾伏
struct View {
    from: f64,
    /// 一格幾秒
    time: f64,
    /// CH1、CH2 一格幾伏
    volts: [f64; 2],
    /// 正中間那條是幾伏。平常是 0；訊號小、墊得高的時候移過去，兩路同一個刻度
    mid: f64,
    /// 中線移走後，一直是 0 V 的那一路畫不下：不畫線，改用字寫
    off: [bool; 2],
}

impl View {
    /// 有週期：最後兩到五個週期（開頭的暫態不佔版面）；沒有（直流、還沒穩定）：整段
    fn of(s: &Scope) -> View {
        let (first, last) = match (s.t.first(), s.t.last()) {
            (Some(&a), Some(&b)) if b > a => (a, b),
            _ => (0.0, 1e-3),
        };
        let period = (s.ch1.hz.or(s.ch2.hz))
            .filter(|hz| hz.is_finite() && *hz > 0.0)
            .map(|hz| 1.0 / hz);
        let (time, from) = match period {
            Some(p) if 2.0 * p <= last - first => {
                let time = step125(2.0 * p / DIV_X);
                (time, (last - time * DIV_X).max(first))
            }
            _ => (step125((last - first) / DIV_X), first),
        };
        // 0 V 在正中間，最高的那點留一點空
        let peak = |trace: &Trace| {
            let seen = s.t.iter().zip(&trace.v).filter(|(t, _)| **t >= from);
            seen.fold(0.0f64, |a, (_, v)| a.max(v.abs()))
        };
        let peaks = [peak(&s.ch1), peak(&s.ch2)];
        let other = peaks[0].max(peaks[1]);
        let volts = peaks.map(|p| {
            // 沒接的那一路跟另一路同一個刻度
            let p = if p > 1e-6 { p } else { other };
            if p > 1e-6 {
                step125(p / (DIV_Y / 2.0 * 0.9))
            } else {
                1.0
            }
        });
        let mut view = View {
            from,
            time,
            volts,
            mid: 0.0,
            off: [false; 2],
        };
        // 小訊號墊在高的電壓上（0.5 V 墊 2 V），0 V 放中間會擠成一條：中線移到訊號那裡、兩路一起放大。
        // 擺不到 5% 的當直流，不放大：一點點漣波不該看起來像大波浪
        let seen = [&s.ch1, &s.ch2].into_iter().zip(peaks);
        let (lo, hi) = (seen.filter(|(_, p)| *p > 1e-6))
            .flat_map(|(trace, _)| s.t.iter().zip(&trace.v))
            .filter(|(t, _)| **t >= from)
            .fold((f64::MAX, f64::MIN), |a, (_, v)| (a.0.min(*v), a.1.max(*v)));
        let wide = hi - lo;
        if period.is_some() && (0.05 * other..0.5 * other).contains(&wide) {
            let per = step125(wide / (DIV_Y * 0.75));
            view.volts = [per; 2];
            view.mid = ((lo + hi) / 2.0 / per).round() * per;
            view.off = peaks.map(|p| p <= 1e-6);
        }
        view
    }

    /// 這一段裡的點：(橫向 0–1, 伏)。時間不是等間隔，照真的時間；開頭那點用內插補齊
    fn points(&self, t: &[f64], v: &[f64]) -> Vec<(f64, f64)> {
        let span = self.time * DIV_X;
        let mut out = vec![];
        let mut before: Option<(f64, f64)> = None;
        for (&t, &v) in t.iter().zip(v) {
            if t >= self.from && t <= self.from + span {
                if let Some((t0, v0)) = before.filter(|b| b.0 < self.from && t > self.from) {
                    let k = (self.from - t0) / (t - t0);
                    out.push((0.0, v0 + (v - v0) * k));
                }
                out.push(((t - self.from) / span, v));
            }
            before = Some((t, v));
        }
        out
    }
}

/// 示波器的大波形圖（實驗桌右欄、手機下面）：10 × 8 格，兩個通道各自的伏特刻度寫在下面。
/// `h` 220–300 剛好；寬 280 起看得清楚
pub fn scope_chart(s: &Scope, w: f64, h: f64, c: &Colors, m: &dyn TextMeasurer) -> Vec<Prim> {
    const PX: f64 = 12.0;
    const ROW: f64 = 16.0;
    const RIGHT: f64 = 34.0;
    let font = make_font(PX, "sans-serif", None);
    let view = View::of(s);
    let light = (c.bg >> 16) & 0xff > 0x80;
    let colors = if light {
        [CH1_LIGHT, CH2_LIGHT]
    } else {
        [CH1, CH2]
    };
    // 下面的刻度放不下一行就換行
    let per = |i: usize| match view.off[i] {
        true => format!("CH{} 0 V", i + 1),
        false => format!("CH{} {}/格", i + 1, si(view.volts[i], "V")),
    };
    let mut says = vec![
        (per(0), colors[0]),
        (per(1), colors[1]),
        (format!("時間 {}/格", si(view.time, "s")), c.fg),
    ];
    if view.mid != 0.0 {
        says.push((format!("中線 {}", si(view.mid, "V")), c.fg));
    }
    let mut at = vec![];
    let (mut x, mut row) = (4.0, 0.0);
    for (say, color) in says {
        let wide = m.measure(&say, &font).width;
        if x + wide > w - 4.0 && x > 4.0 {
            (x, row) = (4.0, row + 1.0);
        }
        at.push((say, x, row, color));
        x += wide + 12.0;
    }
    let (left, top) = (4.0, 6.0);
    let (pw, ph) = (w - left - RIGHT, h - top - (row + 1.0) * ROW - 6.0);
    if !(pw >= 40.0 && ph >= 40.0) {
        return vec![];
    }
    let mut out = vec![Prim::Rect {
        x: 0.0,
        y: 0.0,
        w,
        h,
        color: css(c.bg),
    }];
    let line = |out: &mut Vec<Prim>, pts: &[(f64, f64)], color: u32, width, dash: Vec<f64>| {
        let path = pts.iter().enumerate().map(|(i, &(x, y))| {
            if i == 0 {
                PathOp::MoveTo(x, y)
            } else {
                PathOp::LineTo(x, y)
            }
        });
        out.push(Prim::Stroke {
            path: path.collect(),
            color: css(color),
            width,
            dash,
            cap: LineCap::Butt,
        });
    };
    let words = |out: &mut Vec<Prim>, s: String, x, y, color: u32| {
        out.push(Prim::Text {
            text: s,
            x,
            y,
            font: font.clone(),
            color: css(color),
            align: TextAlign::Left,
            baseline: TextBaseline::Middle,
        });
    };
    for i in 0..=DIV_X as i32 {
        let x = left + pw * f64::from(i) / DIV_X;
        line(&mut out, &[(x, top), (x, top + ph)], c.line, 1.0, vec![]);
    }
    for i in 0..=DIV_Y as i32 {
        let y = top + ph * f64::from(i) / DIV_Y;
        // 中間那條平常是 0 V
        let color = if f64::from(i) == DIV_Y / 2.0 {
            c.muted
        } else {
            c.line
        };
        line(&mut out, &[(left, y), (left + pw, y)], color, 1.0, vec![]);
    }
    let y_of = |v: f64, per: f64| {
        let up = ((v - view.mid) / per).clamp(-DIV_Y / 2.0, DIV_Y / 2.0);
        top + ph / 2.0 - up * ph / DIV_Y
    };
    // 線尾巴的字：兩條收在同一個高度就上下錯開
    let mut tails = [None; 2];
    for (i, trace) in [&s.ch1, &s.ch2].into_iter().enumerate() {
        let pts: Vec<_> = (view.points(&s.t, &trace.v).into_iter())
            .map(|(x, v)| (left + x * pw, y_of(v, view.volts[i])))
            .collect();
        let dash = if i == 1 { vec![7.0, 3.0] } else { vec![] };
        if pts.len() > 1 && !view.off[i] {
            line(&mut out, &pts, colors[i], 2.0, dash);
            tails[i] = pts.last().copied();
        }
    }
    if let [Some(a), Some(b)] = &mut tails {
        if (a.1 - b.1).abs() < PX + 2.0 {
            let mid = ((a.1 + b.1) / 2.0).clamp(top + PX, top + ph - PX);
            let up = if a.1 <= b.1 { -1.0 } else { 1.0 };
            (a.1, b.1) = (mid + up * (PX / 2.0 + 1.0), mid - up * (PX / 2.0 + 1.0));
        }
    }
    for (i, tail) in tails.into_iter().enumerate() {
        if let Some((x, y)) = tail {
            let name = ["CH1", "CH2"][i];
            words(&mut out, name.into(), x.max(left + pw) + 4.0, y, colors[i]);
        }
    }
    for (say, x, row, color) in at {
        words(&mut out, say, x, top + ph + 6.0 + ROW * (row + 0.5), color);
    }
    out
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
        if let (Some((a, b)), "led_red") = (ends(p), p.kind.as_str()) {
            pen.halo(((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0), lab.glow(&p.id));
        }
    }
    for p in &lab.parts {
        match (&p.place, ends(p)) {
            (Place::Desk(n), _) => pen.on_desk(lab, p, *n),
            (_, Some((a, b))) => pen.on_board(lab, p, a, b),
            _ => {}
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
            Place::Board(_) => {
                let (a, b) = ends(p).unwrap_or_default();
                // 三隻腳的本體比兩隻腳的高
                let tall = if three_legs(p) { 1.3 } else { 0.8 };
                (
                    a.0.min(b.0) - 0.8,
                    a.1.min(b.1) - tall,
                    (a.0 - b.0).abs() + 1.6,
                    (a.1 - b.1).abs() + tall * 2.0,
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

    fn second_batch(turned: bool) -> Lab {
        let mut t = sample_table();
        let knob = |key: &str, unit: &str, init: f64| json!([{"key": key, "title": key, "unit": unit, "min": 0, "max": 1e7, "init": init}]);
        t.parts.extend(
            serde_json::from_value::<Vec<nook_core::lab::Kind>>(json!([
                {"kind": "diode", "title": "二極體", "pins": ["A", "K"]},
                {"kind": "rectifier", "title": "整流二極體", "pins": ["A", "K"]},
                {"kind": "zener", "title": "稽納二極體", "pins": ["A", "K"], "set": knob("vz", "V", 5.1)},
                {"kind": "inductor", "title": "電感", "pins": ["1", "2"], "set": knob("mh", "mH", 10.0)},
                {"kind": "pot", "title": "可變電阻", "pins": ["1", "W", "3"], "set": knob("ohm", "Ω", 10000.0)},
                {"kind": "npn", "title": "NPN 電晶體", "pins": ["E", "B", "C"]},
                {"kind": "nmos", "title": "N 通道 MOS", "pins": ["S", "G", "D"]},
                {"kind": "supply", "title": "可調電源", "pins": ["+", "-"], "set": knob("v", "V", 5.0)},
            ]))
            .unwrap(),
        );
        let three = |a: [&'static str; 3]| if turned { [a[2], a[1], a[0]] } else { a };
        Lab::course(
            t,
            &json!({"parts": [
                {"id": "D1", "kind": "diode", "at": ["b2", "b6"]},
                {"id": "D2", "kind": "rectifier", "at": ["b9", "b13"]},
                {"id": "D3", "kind": "zener", "at": ["b16", "b20"]},
                {"id": "L1", "kind": "inductor", "at": ["b23", "b28"]},
                {"id": "P1", "kind": "pot", "at": three(["h3", "h4", "h5"])},
                {"id": "Q1", "kind": "npn", "at": three(["h10", "h11", "h12"])},
                {"id": "M1", "kind": "nmos", "at": three(["h17", "h18", "h19"])},
                {"id": "U1", "kind": "supply"},
            ]}),
        )
        .unwrap()
    }

    // mutation：窄的照樣寫腳名、稽納窄的不寫伏數、電源不讀現在值、轉半圈畫得一樣 → 紅
    #[test]
    fn 第二批零件() {
        let mut l = second_batch(false);
        let narrow = words(&l);
        for w in ["D1", "D2", "D3 5.1 V", "L1", "P1", "Q1", "M1", "5 V", "---"] {
            assert!(narrow.iter().any(|s| s == w), "缺 {w}：{narrow:?}");
        }
        assert!(!narrow.iter().any(|s| s == "B" || s == "G" || s == "W"));
        let wide = format!("{:?}", draw(&l, 800.0));
        for w in [
            "\"E\"",
            "\"B\"",
            "\"C\"",
            "\"S\"",
            "\"G\"",
            "\"W\"",
            "L1 10 mH",
            "P1 10 kΩ",
        ] {
            assert!(wide.contains(w), "缺 {w}");
        }
        assert_ne!(
            format!("{:?}", draw(&l, 800.0)),
            format!("{:?}", draw(&second_batch(true), 800.0))
        );
        let (rev, _) = l.ask().unwrap();
        let reply: Reply =
            serde_json::from_value(json!({"now": {"U1": {"v": 4.2, "i": -0.012}}})).unwrap();
        l.got(rev, Ok(reply));
        let t = words(&l);
        assert!(
            t.iter().any(|s| s == "4.2 V") && t.iter().any(|s| s == "12 mA"),
            "{t:?}"
        );
    }

    /// 正式站算的 1 kHz 方波過 RC
    fn sample() -> Reply {
        serde_json::from_str(include_str!("../tests/scope_rc.json")).unwrap()
    }

    fn bench(shape: f64, warn: bool) -> Lab {
        let knob = |key: &str, unit: &str, init: f64| json!({"key": key, "title": key, "unit": unit, "min": 0, "max": 1e7, "init": init});
        let mut t = sample_table();
        t.parts.extend(
            serde_json::from_value::<Vec<nook_core::lab::Kind>>(json!([
                {"kind": "signal", "title": "訊號產生器", "pins": ["OUT", "GND"], "set": [
                    knob("shape", "", shape), knob("hz", "Hz", 1000.0), knob("vpp", "V", 2.0)]},
                {"kind": "scope", "title": "示波器", "pins": ["CH1", "CH2", "GND"]},
            ]))
            .unwrap(),
        );
        let mut l = Lab::course(
            t,
            &json!({"parts": [{"id": "G1", "kind": "signal"}, {"id": "O1", "kind": "scope"}],
                "wires": [["G1.OUT", "O1.CH1"], ["G1.GND", "O1.GND"]]}),
        )
        .unwrap();
        let (rev, _) = l.ask().unwrap();
        let mut reply = sample();
        if warn {
            reply.warnings = serde_json::from_value(
                json!([{"part": "O1", "code": "ground_clip", "value": 0, "limit": 0, "unit": ""}]),
            )
            .unwrap();
        }
        l.got(rev, Ok(reply));
        l
    }

    fn texts(out: &[Prim]) -> Vec<String> {
        (out.iter())
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    // mutation：儀器畫成一般的盒子、警告不畫、形狀不看 set → 紅
    #[test]
    fn 訊號產生器和示波器在桌上() {
        let l = bench(1.0, false);
        let t = words(&l);
        for w in [
            "1 kHz",
            "2 Vpp",
            "CH1",
            "CH2",
            "OUT",
            "GND",
            "示波器 O1",
            "訊號產生器 G1",
        ] {
            assert!(t.iter().any(|s| s == w), "缺 {w}：{t:?}");
        }
        assert!(!t.iter().any(|s| s == "!"));
        assert!(words(&bench(1.0, true)).iter().any(|s| s == "!"));
        assert_ne!(
            format!("{:?}", draw(&l, 800.0)),
            format!("{:?}", draw(&bench(0.0, false), 800.0))
        );
    }

    // mutation：標籤改回 si（1 奈以下寫成「0 F」）→ 紅
    #[test]
    fn 電容寫得出皮法拉() {
        let mut t = sample_table();
        t.parts.retain(|k| k.kind != "capacitor");
        t.parts.extend(
            serde_json::from_value::<Vec<nook_core::lab::Kind>>(json!([
                {"kind": "capacitor", "title": "電容", "pins": ["+", "-"], "set": [
                    {"key": "uf", "title": "電容", "unit": "µF", "min": 0, "max": 1e4, "init": 1}]},
            ]))
            .unwrap(),
        );
        let l = Lab::course(
            t,
            &json!({"parts": [
                {"id": "C1", "kind": "capacitor", "at": ["b2", "b6"], "set": {"uf": 0.0001}},
                {"id": "C2", "kind": "capacitor", "at": ["b9", "b13"], "set": {"uf": 0.01}},
            ]}),
        )
        .unwrap();
        // 夠寬才寫值
        let t = texts(&draw(&l, 1200.0));
        for w in ["C1 100 pF", "C2 10 nF"] {
            assert!(t.iter().any(|s| s == w), "缺 {w}：{t:?}");
        }
    }

    // mutation：畫整段（暫態佔滿）、當等間隔、刻度不取 1-2-5、CH2 沒接就不畫 → 紅
    #[test]
    fn 大波形圖() {
        let s = sample().scopes.remove("O1").unwrap();
        let v = View::of(&s);
        let cycles = v.time * 10.0 * s.ch1.hz.unwrap();
        assert!((2.0..=5.01).contains(&cycles), "{cycles}");
        assert_eq!(v.volts, [0.5, 0.5]);
        assert_eq!(
            (step125(0.11), step125(0.2), step125(3e-4)),
            (0.2, 0.2, 5e-4)
        );
        let pts = v.points(&s.t, &s.ch1.v);
        assert!(pts[0].0 == 0.0 && pts.iter().all(|p| (0.0..=1.0).contains(&p.0)));
        assert!(pts.windows(2).all(|p| p[0].0 <= p[1].0));
        let gaps: Vec<f64> = pts.windows(2).map(|p| p[1].0 - p[0].0).collect();
        assert!(
            gaps.iter().any(|g| *g > 10.0 * gaps[1].max(1e-6)),
            "照真的時間"
        );

        // CH2 沒接：一條 0 V 的線
        let mut flat = s.clone();
        flat.ch2 = Trace {
            v: vec![0.0; flat.t.len()],
            ..Trace::default()
        };
        assert_eq!(View::of(&flat).volts, [0.5, 0.5]);
        // 小訊號墊得高：中線移到訊號那裡，兩路同一個刻度、填滿大半格，寫出中線是幾伏
        let lift = |s: &Scope, k: f64| {
            let mut s = s.clone();
            for v in s.ch1.v.iter_mut().chain(&mut s.ch2.v) {
                *v = 2.0 + *v * k;
            }
            s
        };
        let up = lift(&s, 0.25);
        let v = View::of(&up);
        assert!((v.mid - 2.0).abs() <= v.volts[0], "{}", v.mid);
        assert!(
            v.volts[0] == v.volts[1] && v.volts[0] <= 0.1,
            "{:?}",
            v.volts
        );
        for x in up.ch1.v.iter().chain(&up.ch2.v) {
            assert!((x - v.mid).abs() <= v.volts[0] * DIV_Y / 2.0, "{x} 出界");
        }
        let t = texts(&scope_chart(&up, 360.0, 240.0, &WAVE.c, &Em));
        assert!(t.iter().any(|x| x.starts_with("中線 ")), "{t:?}");
        // 另一路沒接（0 V）：畫在最下緣會讀成別的電壓，不畫、寫「CH2 0 V」
        let mut one = up.clone();
        one.ch2.v.fill(0.0);
        assert!(View::of(&one).mid > 1.0);
        let t = texts(&scope_chart(&one, 360.0, 240.0, &WAVE.c, &Em));
        assert!(
            t.iter().any(|x| x == "CH2 0 V") && !t.iter().any(|x| x == "CH2"),
            "{t:?}"
        );
        // 0 V 上下的、幾乎是直流的：中線還是 0 V
        assert_eq!(
            (View::of(&s).mid, View::of(&lift(&s, 0.02)).mid),
            (0.0, 0.0)
        );
        let t = texts(&scope_chart(&s, 360.0, 240.0, &WAVE.c, &Em));
        assert!(!t.iter().any(|x| x.starts_with("中線")), "{t:?}");
        // 直流沒有週期：整段
        let mut dc = flat.clone();
        (dc.ch1.hz, dc.ch2.hz) = (None, None);
        assert_eq!(View::of(&dc).from, dc.t[0]);
        for s in [&s, &up, &flat, &dc, &Scope::default()] {
            for w in [280.0, 360.0, 640.0] {
                let out = scope_chart(s, w, 240.0, &WAVE.c, &Em);
                let t = texts(&out);
                assert!(t.iter().any(|x| x.starts_with("時間 ")), "{t:?}");
                if !s.t.is_empty() {
                    assert!(t.iter().any(|x| x == "CH1") && t.iter().any(|x| x == "CH2"));
                }
                let mut boxes = vec![];
                for p in out {
                    if let Prim::Text { text, x, y, .. } = p {
                        let wide = Em.measure(&text, "12px").width;
                        assert!(x >= 0.0 && x + wide <= w && y + 6.0 <= 240.0, "{w} {text}");
                        for (o, b) in &boxes {
                            let b: &[f64; 4] = b;
                            let hit = x < b[2] && b[0] < x + wide && (y - b[1]).abs() < 12.0;
                            assert!(!hit, "{w} {text} 疊到 {o}");
                        }
                        boxes.push((text, [x, y, x + wide, y]));
                    }
                }
            }
        }
    }

    /// 看樣子：NOOK_SCOPE_SVG=<資料夾> cargo test -p nook-draw 畫示波器樣張 -- --ignored
    #[test]
    #[ignore]
    fn 畫示波器樣張() {
        use qt_chart::render::svg::{svg, Layer};
        let Some(dir) = std::env::var_os("NOOK_SCOPE_SVG") else {
            return;
        };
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
        let s = sample().scopes.remove("O1").unwrap();
        for (name, theme) in [("dark", &WAVE), ("light", &light)] {
            let save = |file: String, w: f64, h: f64, p: &[Prim]| {
                let layer = Layer {
                    origin: (0.0, 0.0),
                    clip: (0.0, 0.0, w, h),
                    prims: p,
                };
                let s = svg(w, h, 1.0, &css(theme.c.bg), &[layer]);
                std::fs::write(std::path::Path::new(&dir).join(file), s).unwrap();
            };
            for w in [280.0, 640.0] {
                let p = scope_chart(&s, w, 260.0, &theme.c, &Em);
                save(format!("chart-{name}-{w}.svg"), w, 260.0, &p);
            }
            for w in [400.0, 800.0] {
                let l = bench(1.0, true);
                let b = l.bounds();
                let cam = Camera::fit(b, w);
                let h = (b[3] - b[1]) * cam.k;
                let p = prims(&l, &cam, w, h, theme, &Em);
                save(format!("desk-{name}-{w}.svg"), w, h, &p);
            }
        }
    }

    // mutation：名字對錯顏色、金銀沒分 → 紅
    #[test]
    fn 色環的顏色() {
        let of = |v: f64| bands(v).iter().map(|b| band(b)).collect::<Vec<_>>();
        assert_eq!(of(330.0), [BANDS[3], BANDS[3], BANDS[1]], "橙橙棕");
        assert_eq!(of(1.0), [BANDS[1], BANDS[0], GOLD]);
        assert_eq!(of(0.1), [BANDS[1], BANDS[0], SILVER]);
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
        let mut two = second_batch(false);
        let (rev, _) = two.ask().unwrap();
        let reply: Reply = serde_json::from_value(json!({
            "now": {"U1": {"v": 5.0, "i": -0.012}},
            "warnings": [{"part": "Q1", "code": "too_hot", "value": 1.0, "limit": 0.6, "unit": "W"}]
        }))
        .unwrap();
        two.got(rev, Ok(reply));
        let turned = second_batch(true);
        for (name, theme, w, l) in [
            ("dark-800", &WAVE, 800.0, &l),
            ("light-400", &light, 400.0, &l),
            ("2-dark-800", &WAVE, 800.0, &two),
            ("2-dark-400", &WAVE, 400.0, &two),
            ("2-light-800", &light, 800.0, &two),
            ("2-light-400", &light, 400.0, &two),
            ("2-turned", &light, 800.0, &turned),
        ] {
            let b = l.bounds();
            let cam = Camera::fit(b, w);
            let h = (b[3] - b[1]) * cam.k;
            let p = prims(l, &cam, w, h, theme, &Em);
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
