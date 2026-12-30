//! 電路圖會動（#1452）：xschem 圖上的線照那一刻的電壓上色、點沿線跑表示電流方向和大小。
//! 電壓、每個元件的電流由後端給（`run.anim`）；這裡只做「照圖」的事：元件腳的電流在同一條網路的
//! 線上怎麼分（樹狀的線只有一種分法），和點走到哪。電腦版、手機同一份。

use crate::sch::around_words;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashMap};

use serde::Deserialize;

use crate::sch::{Bounds, SchView};

/// 一輪（anim 的 t 從頭到尾，通常一個週期）放慢成幾秒
const LOOP_S: f64 = 4.0;
/// 點和點隔多遠（圖座標；xschem 格點是 10）
const GAP: f64 = 20.0;
/// 框圖時四周多留多少（圖座標）
const MARGIN: f64 = 30.0;
/// 比這個小的電流不畫點（安培）。後端的電流取到 1 mA，不通的線加起來可能差 1 mA
const STILL: f64 = 1.5e-3;
const ZERO: u32 = 0x6e727c;
const PLUS: u32 = 0xf0a43c;
const MINUS: u32 = 0x4c9bff;

/// 後端的 `run.anim`：t 是 ns，nets 以線的標籤為名（伏特），branches 以元件名為名（安培，第一支腳流進為正）
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Anim {
    pub t: Vec<f64>,
    pub nets: HashMap<String, Vec<f64>>,
    pub branches: HashMap<String, Vec<f64>>,
}

impl Anim {
    fn sound(&self) -> bool {
        let n = self.t.len();
        n > 1
            && self.t.iter().all(|t| t.is_finite())
            && self.t.windows(2).all(|w| w[0] < w[1])
            && (self.nets.values().chain(self.branches.values()))
                .all(|v| v.len() == n && v.iter().all(|x| x.is_finite()))
    }

    fn at(&self, v: &[f64], t: f64) -> f64 {
        let i = self
            .t
            .partition_point(|x| *x < t)
            .clamp(1, self.t.len() - 1);
        let (a, b) = (self.t[i - 1], self.t[i]);
        v[i - 1] + (v[i] - v[i - 1]) * ((t - a) / (b - a)).clamp(0.0, 1.0)
    }
}

/// 一段線：電流 a → b ＝ Σ 係數 × 那個元件的電流
#[derive(Debug, Clone, PartialEq)]
struct Seg {
    a: (f64, f64),
    b: (f64, f64),
    net: String,
    flow: Vec<(String, f64)>,
}

type At = (i64, i64);

fn key(x: f64, y: f64) -> At {
    ((x * 100.0).round() as i64, (y * 100.0).round() as i64)
}

/// p 是不是在線段 a–b 中間（不含兩端）
fn inside(p: At, a: At, b: At) -> bool {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (px, py) = (p.0 - a.0, p.1 - a.1);
    let dot = px as i128 * dx as i128 + py as i128 * dy as i128;
    p != a
        && p != b
        && px as i128 * dy as i128 == py as i128 * dx as i128
        && dot > 0
        && dot < (dx as i128).pow(2) + (dy as i128).pow(2)
}

fn segments(view: &SchView) -> Vec<Seg> {
    let mut out = vec![];
    for net in &view.nets {
        let Some(name) = &net.name else { continue };
        let pins: Vec<(At, &str, f64)> = (net.pins.iter())
            .filter_map(|&(i, k)| {
                let e = view.instances.get(i)?;
                let p = e.pins.get(k)?;
                // 兩支腳的才是元件：第一支腳電流離開線、第二支腳流回線上。標籤、接地只有一支
                (e.pins.len() == 2).then(|| {
                    let sign = if k == 0 { -1.0 } else { 1.0 };
                    (key(p.x, p.y), e.name.as_str(), sign)
                })
            })
            .collect();
        let ends: Vec<At> = (net.wires.iter())
            .flat_map(|w| [key(w[0], w[1]), key(w[2], w[3])])
            .chain(pins.iter().map(|p| p.0))
            .collect();
        // 別的線頭、腳落在中間的地方切開
        let mut next: BTreeMap<At, Vec<At>> = BTreeMap::new();
        for w in &net.wires {
            let (a, b) = (key(w[0], w[1]), key(w[2], w[3]));
            let mut pts: Vec<At> = ends.iter().copied().filter(|p| inside(*p, a, b)).collect();
            pts.extend([a, b]);
            pts.sort_by_key(|p| (p.0 - a.0).abs() + (p.1 - a.1).abs());
            pts.dedup();
            for s in pts.windows(2) {
                if !next.entry(s[0]).or_default().contains(&s[1]) {
                    next.entry(s[0]).or_default().push(s[1]);
                    next.entry(s[1]).or_default().push(s[0]);
                }
            }
        }
        // 每一塊走一棵樹；一段線上的電流＝它後面那半邊所有腳流進來的總和
        let mut parent: BTreeMap<At, Option<At>> = BTreeMap::new();
        let mut order = vec![];
        for &root in next.keys() {
            if parent.contains_key(&root) {
                continue;
            }
            parent.insert(root, None);
            let mut todo = vec![root];
            while let Some(p) = todo.pop() {
                order.push(p);
                for &c in &next[&p] {
                    if let Entry::Vacant(e) = parent.entry(c) {
                        e.insert(Some(p));
                        todo.push(c);
                    }
                }
            }
        }
        let mut sum: HashMap<At, BTreeMap<&str, f64>> = HashMap::new();
        for (at, inst, sign) in &pins {
            *sum.entry(*at).or_default().entry(inst).or_default() += sign;
        }
        for c in order.into_iter().rev() {
            let Some(p) = parent[&c] else { continue };
            let have = sum.remove(&c).unwrap_or_default();
            let up = sum.entry(p).or_default();
            for (k, v) in &have {
                *up.entry(k).or_default() += v;
            }
            let xy = |a: At| (a.0 as f64 / 100.0, a.1 as f64 / 100.0);
            out.push(Seg {
                a: xy(c),
                b: xy(p),
                net: name.clone(),
                flow: (have.into_iter())
                    .filter(|(_, v)| *v != 0.0)
                    .map(|(k, v)| (k.to_owned(), v))
                    .collect(),
            });
        }
    }
    out
}

/// 這一刻要畫的（圖座標）：線和顏色、點的位置、每條網路寫一次電壓
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Frame {
    pub wires: Vec<([f64; 4], u32)>,
    pub dots: Vec<(f64, f64)>,
    pub labels: Vec<Label>,
}

/// 電壓寫在線上那一點的哪一邊（橫線上下置中、直線右邊）
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Side {
    Above,
    Below,
    Right,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Label {
    pub x: f64,
    pub y: f64,
    pub side: Side,
    pub text: String,
}

/// 播到哪、點走到哪
#[derive(Debug, Clone)]
pub struct Player {
    segs: Vec<Seg>,
    anim: Anim,
    /// 現在這一刻（ns），跟曲線同一把尺
    pub t: f64,
    phase: Vec<f64>,
    vmax: f64,
    bounds: Bounds,
}

impl Player {
    /// 資料壞掉、圖上沒有對得到名字的線是 None
    pub fn new(view: &SchView, anim: &Anim) -> Option<Self> {
        let segs = segments(view);
        let known = segs.iter().any(|s| anim.nets.contains_key(&s.net));
        // 只框線和元件（含旁邊的字）：標題、說明文字不算，不然圖縮得很小
        let mut b = Bounds {
            x1: f64::MAX,
            y1: f64::MAX,
            x2: f64::MIN,
            y2: f64::MIN,
        };
        let parts = view.instances.iter().filter(|i| !i.pins.is_empty());
        for (x, y) in (segs.iter().flat_map(|s| [s.a, s.b]))
            .chain(parts.flat_map(|i| [(i.bbox.x1, i.bbox.y1), (i.bbox.x2, i.bbox.y2)]))
        {
            (b.x1, b.y1) = (b.x1.min(x - MARGIN), b.y1.min(y - MARGIN));
            (b.x2, b.y2) = (b.x2.max(x + MARGIN), b.y2.max(y + MARGIN));
        }
        (anim.sound() && known).then(|| Self {
            bounds: around_words(&view.shapes, b),
            phase: vec![GAP / 3.0; segs.len()],
            vmax: (anim.nets.values().flatten()).fold(1e-9, |m, v| m.max(v.abs())),
            t: anim.t[0],
            anim: anim.clone(),
            segs,
        })
    }

    /// 畫面該框住的範圍（圖座標）
    pub fn bounds(&self) -> Bounds {
        self.bounds
    }

    /// 頭尾時間（ns）
    pub fn range(&self) -> (f64, f64) {
        (self.anim.t[0], self.anim.t[self.anim.t.len() - 1])
    }

    /// 換旋鈕：同一張圖換一份資料，播到哪照舊
    pub fn load(&mut self, anim: &Anim) -> bool {
        if *anim == self.anim {
            return true;
        }
        if !anim.sound() {
            return false;
        }
        self.vmax = (anim.nets.values().flatten()).fold(1e-9, |m, v| m.max(v.abs()));
        self.anim = anim.clone();
        self.seek(self.t);
        true
    }

    /// 拖到某一刻
    pub fn seek(&mut self, t: f64) {
        let (a, b) = self.range();
        self.t = t.clamp(a, b);
    }

    fn current(&self, s: &Seg) -> f64 {
        (s.flow.iter())
            .filter_map(|(name, k)| Some(k * self.anim.at(self.anim.branches.get(name)?, self.t)))
            .sum()
    }

    /// 過了 `dt` 秒（真的時間）：時間往前、到尾巴繞回頭；點照電流走
    pub fn step(&mut self, dt: f64) {
        let dt = dt.clamp(0.0, 0.1);
        let (a, b) = self.range();
        self.t = a + (self.t - a + dt / LOOP_S * (b - a)).rem_euclid(b - a);
        for i in 0..self.segs.len() {
            let amps = self.current(&self.segs[i]);
            if amps.abs() > STILL {
                // 開根號：幾毫安和幾百毫安都看得出在動
                let speed = amps.signum() * (12.0 + (amps.abs() * 1000.0).sqrt() * 9.0).min(400.0);
                self.phase[i] = (self.phase[i] + speed * dt).rem_euclid(GAP);
            }
        }
    }

    pub fn frame(&self) -> Frame {
        let mut out = Frame::default();
        // 每條網路在它最長那一段旁邊寫一次
        let mut spot: BTreeMap<&str, (f64, (f64, f64), Side)> = BTreeMap::new();
        let top = (self.segs.iter()).fold(f64::MAX, |m, s| m.min(s.a.1).min(s.b.1));
        for (s, phase) in self.segs.iter().zip(&self.phase) {
            let v = (self.anim.nets.get(&s.net)).map(|v| self.anim.at(v, self.t));
            let k = (v.unwrap_or(0.0).abs() / (self.vmax * 0.6)).min(1.0);
            let color = mix(ZERO, if v.unwrap_or(0.0) < 0.0 { MINUS } else { PLUS }, k);
            out.wires.push(([s.a.0, s.a.1, s.b.0, s.b.1], color));
            let (dx, dy) = (s.b.0 - s.a.0, s.b.1 - s.a.1);
            let len = dx.hypot(dy);
            if len <= 0.0 {
                continue;
            }
            // 接地那條永遠是 0，不寫
            if s.net != "0" && v.is_some() {
                let mid = ((s.a.0 + s.b.0) / 2.0, (s.a.1 + s.b.1) / 2.0);
                // 中間的橫線寫在下面（上面常是元件的名字）
                let side = match () {
                    _ if dy != 0.0 => Side::Right,
                    _ if s.a.1 > top => Side::Below,
                    _ => Side::Above,
                };
                let best = spot.entry(&s.net).or_insert((0.0, mid, side));
                if len > best.0 {
                    *best = (len, mid, side);
                }
            }
            if self.current(s).abs() <= STILL {
                continue;
            }
            let mut d = *phase;
            while d <= len {
                out.dots.push((s.a.0 + dx * d / len, s.a.1 + dy * d / len));
                d += GAP;
            }
        }
        for (net, (_, (x, y), side)) in spot {
            let v = self.anim.at(&self.anim.nets[net], self.t);
            let text = format!("{net} {v:.1} V");
            out.labels.push(Label { x, y, side, text });
        }
        out
    }
}

/// a → b 走 k（0–1）
fn mix(a: u32, b: u32, k: f64) -> u32 {
    let ch = |c: u32, s: u32| ((c >> s) & 0xff) as f64;
    [16, 8, 0].iter().fold(0, |acc, &s| {
        acc | (((ch(a, s) + (ch(b, s) - ch(a, s)) * k).round() as u32) << s)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 電源（左）→ 電阻（中）和電容（右）並聯：上下兩條線各有一個分岔
    fn view() -> SchView {
        let two = "B 5 -2.5 -32.5 2.5 -27.5 {name=p}\nB 5 -2.5 27.5 2.5 32.5 {name=m}\n";
        let sch = "v {xschem version=3.4.5 file_version=1.2}\n\
            N 0 -100 100 -100 {lab=hi}\nN 100 -100 200 -100 {lab=hi}\n\
            N 0 0 200 0 {lab=0}\n\
            N 0 -100 0 -80 {lab=hi}\nN 0 -20 0 0 {lab=0}\n\
            N 100 -100 100 -80 {lab=hi}\nN 100 -20 100 0 {lab=0}\n\
            N 200 -100 200 -80 {lab=hi}\nN 200 -20 200 0 {lab=0}\n\
            C {two.sym} 0 -50 0 0 {name=V1}\n\
            C {two.sym} 100 -50 0 0 {name=R1}\n\
            C {two.sym} 200 -50 0 0 {name=C1}\n";
        SchView::parse(sch, |n| (n == "two.sym").then(|| two.to_owned())).unwrap()
    }

    fn anim() -> Anim {
        serde_json::from_value(serde_json::json!({
            "t": [0, 100],
            "nets": {"hi": [10, -10], "0": [0, 0]},
            // V1 供電：電流從第一支腳（上）流進是負的
            "branches": {"V1": [-0.3, -0.3], "R1": [0.1, 0.1], "C1": [0.2, 0.2]}
        }))
        .unwrap()
    }

    /// 線 a→b 的電流（往右、往下為正）
    fn flow(p: &Player, a: (f64, f64), b: (f64, f64)) -> f64 {
        for s in &p.segs {
            if (s.a, s.b) == (a, b) {
                return p.current(s);
            }
            if (s.a, s.b) == (b, a) {
                return -p.current(s);
            }
        }
        panic!("沒有這段 {a:?} {b:?}")
    }

    // mutation：範圍不算字 → 往左寫的型號超出左緣，窄的畫面第一個字被切掉
    #[test]
    fn 範圍裝得下元件旁邊的型號() {
        let two = "B 5 -2.5 -32.5 2.5 -27.5 {name=p}\nB 5 -2.5 27.5 2.5 32.5 {name=m}\n\
            T {D1N4002} 15 -6 0 0 0.2 0.2 {}\n";
        // 轉半圈：字從 x=-15 往左寫，7 個字約 47 寬
        let sch = "v {xschem version=3.4.5 file_version=1.2}\n\
            N 0 -100 0 -80 {lab=hi}\nN 0 -20 0 0 {lab=0}\n\
            C {two.sym} 0 -50 2 0 {name=V1}\n\
            T {很長很長很長很長的說明文字} -900 0 0 0 0.4 0.4 {}\n";
        let v = SchView::parse(sch, |n| (n == "two.sym").then(|| two.to_owned())).unwrap();
        let b = Player::new(&v, &anim()).unwrap().bounds();
        assert!(b.x1 <= -61.0, "{}", b.x1);
        // 外面的說明文字不算
        assert!(b.x1 > -200.0, "{}", b.x1);
    }

    // mutation：腳的正負寫反、分岔後沒減掉、線沒在分岔點切開 → 這幾個數字不對
    #[test]
    fn 電流照線路分() {
        let p = Player::new(&view(), &anim()).unwrap();
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} {b}");
        // 上面：從電源往右 0.3，到電阻分走 0.1，剩 0.2 去電容
        near(flow(&p, (0., -100.), (100., -100.)), 0.3);
        near(flow(&p, (100., -100.), (200., -100.)), 0.2);
        near(flow(&p, (100., -100.), (100., -80.)), 0.1);
        // 下面的接地線是一整條（沒有中間端點），要在分岔點切開：往左流回電源
        near(flow(&p, (0., 0.), (100., 0.)), -0.3);
        near(flow(&p, (100., 0.), (200., 0.)), -0.2);
    }

    #[test]
    fn 播放_上色_點() {
        let mut p = Player::new(&view(), &anim()).unwrap();
        let f = p.frame();
        assert!(f.labels.iter().any(|l| l.text == "hi 10.0 V"));
        assert!(f.labels.iter().all(|l| !l.text.starts_with("0 ")));
        assert!(f.wires.iter().any(|w| w.1 == PLUS));
        assert!(!f.dots.is_empty());
        p.step(0.1);
        assert!((p.t - 2.5).abs() < 1e-9, "4 秒一輪：{}", p.t);
        assert_ne!(p.frame().dots, f.dots);
        p.seek(100.0);
        assert!(p.frame().wires.iter().any(|w| w.1 == MINUS));
        // 繞回頭
        p.step(0.1);
        assert!(p.t < 3.0, "{}", p.t);
        // 點數不夠、長度對不上的資料不收
        let bad = Anim {
            t: vec![0.0],
            ..anim()
        };
        assert!(Player::new(&view(), &bad).is_none());
        assert!(!p.load(&bad));
    }
}
