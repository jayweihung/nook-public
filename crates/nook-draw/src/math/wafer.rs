//! 切成小晶片（課 chip-chiplet-01）：一片 12 吋晶圓上撒缺陷，同樣 800 平方毫米的電路切成幾塊，
//! 看各湊得出幾套。切小良率高，但是多出互連的面積，裝起來每塊都可能失敗。
use super::inference::{index, press, saved, seen};
use super::*;

const PIECES: [u32; 5] = [1, 2, 4, 8, 16];
/// 一塊的寬、高（mm），還沒加互連；順序同 PIECES
const SIZE: [(f64, f64); 5] = [
    (25.0, 32.0),
    (25.0, 16.0),
    (12.5, 16.0),
    (12.5, 8.0),
    (6.25, 8.0),
];
/// 每平方公分幾個缺陷
const DENSITY: [f64; 4] = [0.05, 0.1, 0.2, 0.5];
/// 互連多占幾 %（切了才有）
const EXTRA: [u32; 3] = [5, 10, 20];
/// 一塊裝上去成功的機會（%）
const BOND: [f64; 3] = [97.0, 99.0, 99.9];
/// 晶圓半徑 150 mm，最外圈 3 mm 不用
const R: f64 = 147.0;

const SIDE: f64 = 10.0;
const HEAD: f64 = 44.0;
const FOOT: f64 = 30.0;

/// xorshift32，出 0..1；同一個種子每次一樣
struct Dice(u32);

impl Dice {
    fn new(seed: u32) -> Self {
        Self(seed.wrapping_mul(2_654_435_761).max(1))
    }

    fn roll(&mut self) -> f64 {
        let x = &mut self.0;
        *x ^= *x << 13;
        *x ^= *x >> 17;
        *x ^= *x << 5;
        f64::from(*x) / 4_294_967_296.0
    }
}

/// 缺陷的位置（mm，晶圓中心是 0）：總數是密度乘面積，位置亂撒
fn spots(density: f64, seed: u32) -> Vec<(f64, f64)> {
    let want = (density * std::f64::consts::PI * R * R / 100.0).round() as usize;
    let mut dice = Dice::new(seed);
    let mut out = Vec::with_capacity(want);
    while out.len() < want {
        let x = (2.0 * dice.roll() - 1.0) * R;
        let y = (2.0 * dice.roll() - 1.0) * R;
        if x * x + y * y <= R * R {
            out.push((x, y));
        }
    }
    out
}

/// 一塊：左下角、裡面有沒有缺陷
struct Die {
    x: f64,
    y: f64,
    bad: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Wafer {
    cut: usize,
    density: usize,
    extra: usize,
    bond: usize,
    seed: u32,
    /// 換之前裝好幾套
    last: Option<u32>,
}

impl Wafer {
    pub(super) fn new(params: &Value) -> Self {
        let pick = |key: &str, list: &[f64], default: usize| {
            let v = params[key].as_f64();
            list.iter().position(|n| v == Some(*n)).unwrap_or(default)
        };
        let seed = params["seed"].as_u64().filter(|s| (1..=9999).contains(s));
        Self {
            cut: pick("cut", &PIECES.map(f64::from), 0),
            density: pick("density", &DENSITY, 1),
            extra: pick("extra", &EXTRA.map(f64::from), 1),
            bond: pick("bond", &BOND, 1),
            seed: seed.unwrap_or(1) as u32,
            last: None,
        }
    }

    fn size(&self) -> (f64, f64) {
        let (w, h) = SIZE[self.cut];
        let more = if self.cut == 0 {
            0.0
        } else {
            f64::from(EXTRA[self.extra]) / 100.0
        };
        (w * (1.0 + more), h)
    }

    /// 整塊都在圓裡的那些
    fn dies(&self) -> Vec<Die> {
        let (w, h) = self.size();
        let (across, down) = ((R / w) as i32 + 1, (R / h) as i32 + 1);
        let hits = spots(DENSITY[self.density], self.seed);
        let mut out = vec![];
        for j in -down..down {
            for i in -across..across {
                let (x, y) = (f64::from(i) * w, f64::from(j) * h);
                let far = x.abs().max((x + w).abs()).hypot(y.abs().max((y + h).abs()));
                if far <= R {
                    let bad =
                        (hits.iter()).any(|&(a, b)| x <= a && a < x + w && y <= b && b < y + h);
                    out.push(Die { x, y, bad });
                }
            }
        }
        out
    }

    /// [切出幾塊, 好的幾塊, 湊出幾套, 裝好剩幾套]
    fn count(&self) -> [u32; 4] {
        let dies = self.dies();
        let good = dies.iter().filter(|d| !d.bad).count() as u32;
        let n = PIECES[self.cut];
        let sets = good / n;
        let stand = (BOND[self.bond] / 100.0).powi(n as i32);
        let left = (f64::from(sets) * stand + 1e-9) as u32;
        [dies.len() as u32, good, sets, left]
    }

    fn headline(&self, [_, _, sets, left]: [u32; 4]) -> String {
        if sets == 0 {
            "一套都湊不出來".into()
        } else {
            format!("湊出 {sets} 套，裝好剩 {left} 套")
        }
    }

    fn lines(&self) -> Vec<Line> {
        let now = self.count();
        let [all, good, _, left] = now;
        let (w, h) = self.size();
        let moved = self.last.map_or(String::new(), |was| match left.cmp(&was) {
            std::cmp::Ordering::Greater => format!("（多 {} 套）", left - was),
            std::cmp::Ordering::Less => format!("（少 {} 套）", was - left),
            std::cmp::Ordering::Equal => "（沒變）".into(),
        });
        let rate = f64::from(good) / f64::from(all) * 100.0;
        vec![
            line("結果", self.headline(now), Tone::Plain),
            line(
                "一塊多大",
                format!("{} 平方毫米", num(w * h, 1)),
                Tone::Plain,
            ),
            line(
                "好的",
                format!("{all} 塊裡 {good} 塊，{rate:.0} %"),
                Tone::Plain,
            ),
            line("裝好", format!("{left} 套{moved}"), Tone::Plain),
        ]
    }

    /// 晶圓畫多大（直徑）
    fn across(w: f64) -> f64 {
        (w - 2.0 * SIDE).min(420.0)
    }
}

impl Panel for Wafer {
    fn parts(&self) -> Vec<Part> {
        let pick = |key: &str, label: &str, options: Vec<String>, at| Knob::Pick {
            key: key.into(),
            label: label.into(),
            options,
            at,
        };
        let some = |list: &[f64], tail: &str| list.iter().map(|v| format!("{v}{tail}")).collect();
        let mut cuts: Vec<String> = PIECES.iter().map(|n| n.to_string()).collect();
        cuts[0] = "不切".into();
        vec![Part {
            knobs: vec![
                pick("cut", "切成幾塊", cuts, self.cut),
                pick(
                    "density",
                    "每平方公分幾個缺陷",
                    some(&DENSITY, ""),
                    self.density,
                ),
                pick(
                    "extra",
                    "互連多占（切了才有）",
                    EXTRA.iter().map(|v| format!("{v} %")).collect(),
                    self.extra,
                ),
                pick("bond", "一塊裝上去成功", some(&BOND, " %"), self.bond),
                press("again", "換一片晶圓"),
            ],
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, w: f64) -> f64 {
        HEAD + 10.0 + Self::across(w) + FOOT
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let bar = mix(c.c.bg, c.c.accent, 0.18);
        fill(&mut out, SIDE, 4.0, w - 2.0 * SIDE, HEAD - 4.0, bar);
        let mid = 4.0 + (HEAD - 4.0) / 2.0;
        let said = self.headline(self.count());
        text(&mut out, said, w / 2.0, mid, c.c.fg, TextAlign::Center);

        let size = Self::across(w);
        let (cx, cy) = (w / 2.0, HEAD + 10.0 + size / 2.0);
        // 圓是 150 mm，留一點給線寬
        let s = (size / 2.0 - 2.0) / 150.0;
        out.push(Prim::Stroke {
            path: vec![
                PathOp::MoveTo(cx + 150.0 * s, cy),
                PathOp::Arc(cx, cy, 150.0 * s, 0.0, std::f64::consts::TAU, false),
                PathOp::Close,
            ],
            color: css(c.c.muted),
            width: 1.5,
            dash: Vec::new(),
            cap: LineCap::Butt,
        });
        let (dw, dh) = self.size();
        let (good, bad) = (mix(c.c.bg, c.c.accent, 0.75), mix(c.c.bg, c.x, 0.9));
        for d in self.dies() {
            // 塊跟塊中間空一點，看得出是分開的
            let (x, y) = (cx + d.x * s + 0.5, cy + d.y * s + 0.5);
            let (pw, ph) = (dw * s - 1.0, dh * s - 1.0);
            if d.bad {
                out.push(Prim::Stroke {
                    path: vec![
                        PathOp::RoundRect(x + 0.5, y + 0.5, pw - 1.0, ph - 1.0, [0.0; 4]),
                        PathOp::Close,
                    ],
                    color: css(bad),
                    width: 1.0,
                    dash: Vec::new(),
                    cap: LineCap::Butt,
                });
            } else {
                fill(&mut out, x, y, pw, ph, good);
            }
        }
        for (x, y) in spots(DENSITY[self.density], self.seed) {
            dot_at(&mut out, cx + x * s, cy + y * s, 1.8, c.c.fg);
        }
        let y = HEAD + 10.0 + size + FOOT / 2.0;
        let said = "實心：好的　空框：有缺陷　點：缺陷";
        text(&mut out, said, w / 2.0, y, c.c.muted, TextAlign::Center);
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        let before = self.clone();
        match key {
            "cut" => self.cut = index(v, PIECES.len() - 1),
            "density" => self.density = index(v, DENSITY.len() - 1),
            // 沒切就沒有互連，按了不動
            "extra" if self.cut > 0 => self.extra = index(v, EXTRA.len() - 1),
            "bond" => self.bond = index(v, BOND.len() - 1),
            "again" => self.seed = self.seed % 9999 + 1,
            _ => {}
        }
        if *self != before {
            self.last = Some(before.count()[3]);
        }
    }

    fn save(&self) -> Value {
        json!({"cut": self.cut, "density": self.density, "extra": self.extra,
            "bond": self.bond, "seed": self.seed})
    }

    fn load(&mut self, v: &Value) {
        self.cut = saved(v, "cut", self.cut, PIECES.len() - 1);
        self.density = saved(v, "density", self.density, DENSITY.len() - 1);
        self.extra = saved(v, "extra", self.extra, EXTRA.len() - 1);
        self.bond = saved(v, "bond", self.bond, BOND.len() - 1);
        self.seed = saved(v, "seed", self.seed as usize, 9999).max(1) as u32;
        self.last = None;
    }

    fn seen(&self) -> Vec<String> {
        let how = match self.cut {
            0 => "不切".to_string(),
            i => format!("切成 {} 塊、互連多占 {} %", PIECES[i], EXTRA[self.extra]),
        };
        let (d, b) = (DENSITY[self.density], BOND[self.bond]);
        seen(
            format!("{how}、每平方公分 {d} 個缺陷、一塊裝上去成功 {b} %"),
            self.parts(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    /// 種子 1：缺陷 幾塊 互連% | 切出 好的 套數 裝好（97、99、99.9 %）
    const TABLE: &str = "
0.05 1 10 64 43 43 41 42 42
0.05 2 5 136 109 54 50 52 53
0.05 2 10 132 108 54 50 52 53
0.05 2 20 112 87 43 40 42 42
0.05 4 5 288 259 64 56 61 63
0.05 4 10 272 244 61 54 58 60
0.05 4 20 244 216 54 47 51 53
0.05 8 5 592 561 70 54 64 69
0.05 8 10 564 534 66 51 60 65
0.05 8 20 504 474 59 46 54 58
0.05 16 5 1212 1180 73 44 62 71
0.05 16 10 1164 1131 70 42 59 68
0.05 16 20 1056 1026 64 39 54 62
0.1 1 10 64 28 28 27 27 27
0.1 2 5 136 90 45 42 44 44
0.1 2 10 132 90 45 42 44 44
0.1 2 20 112 74 37 34 36 36
0.1 4 5 288 236 59 52 56 58
0.1 4 10 272 224 56 49 53 55
0.1 4 20 244 193 48 42 46 47
0.1 8 5 592 536 67 52 61 66
0.1 8 10 564 510 63 49 58 62
0.1 8 20 504 449 56 43 51 55
0.1 16 5 1212 1150 71 43 60 69
0.1 16 10 1164 1104 69 42 58 67
0.1 16 20 1056 995 62 38 52 61
0.2 1 10 64 19 19 18 18 18
0.2 2 5 136 59 29 27 28 28
0.2 2 10 132 60 30 28 29 29
0.2 2 20 112 51 25 23 24 24
0.2 4 5 288 192 48 42 46 47
0.2 4 10 272 181 45 39 43 44
0.2 4 20 244 159 39 34 37 38
0.2 8 5 592 485 60 47 55 59
0.2 8 10 564 460 57 44 52 56
0.2 8 20 504 401 50 39 46 49
0.2 16 5 1212 1093 68 41 57 66
0.2 16 10 1164 1049 65 39 55 63
0.2 16 20 1056 942 58 35 49 57
0.5 1 10 64 1 1 0 0 0
0.5 2 5 136 18 9 8 8 8
0.5 2 10 132 19 9 8 8 8
0.5 2 20 112 15 7 6 6 6
0.5 4 5 288 110 27 23 25 26
0.5 4 10 272 100 25 22 24 24
0.5 4 20 244 79 19 16 18 18
0.5 8 5 592 357 44 34 40 43
0.5 8 10 564 331 41 32 37 40
0.5 8 20 504 285 35 27 32 34
0.5 16 5 1212 937 58 35 49 57
0.5 16 10 1164 891 55 33 46 54
0.5 16 20 1056 788 49 30 41 48
";

    fn at(density: f64, cut: u32, extra: u32, bond: f64, seed: u32) -> Wafer {
        Wafer::new(
            &json!({"density": density, "cut": cut, "extra": extra, "bond": bond, "seed": seed}),
        )
    }

    // mutation：互連的面積、圓邊、缺陷落在哪塊、每塊都要裝成功，任一算錯 → 紅
    #[test]
    fn 跟規格的表一樣() {
        for row in TABLE.trim().lines() {
            let f: Vec<&str> = row.split(' ').collect();
            let n = |i: usize| f[i].parse::<u32>().unwrap();
            for (i, bond) in BOND.into_iter().enumerate() {
                let got = at(f[0].parse().unwrap(), n(1), n(2), bond, 1).count();
                assert_eq!(got, [n(3), n(4), n(5), n(6 + i)], "{row} {bond}");
            }
        }
        let other = |seed| PIECES.map(|n| at(0.1, n, 10, 99.0, seed).count()[1]);
        assert_eq!(other(2), [33, 86, 221, 507, 1100]);
        assert_eq!(other(3), [27, 83, 217, 504, 1101]);
        assert_eq!(other(9999), [26, 83, 216, 505, 1101]);
    }

    fn values(m: &Math) -> Vec<String> {
        m.parts()[0].lines.iter().map(|l| l.value.clone()).collect()
    }

    // mutation：沒寫差幾套、不切時互連會動、換晶圓沒換、重開掉選擇、收了清單外的值 → 紅
    #[test]
    fn 換了寫差幾套_用不到的不動_重開接回() {
        let fresh = || Math::new("wafer", &json!({})).unwrap();
        let mut m = fresh();
        assert_eq!(
            values(&m),
            [
                "湊出 28 套，裝好剩 27 套",
                "800 平方毫米",
                "64 塊裡 28 塊，44 %",
                "27 套"
            ]
        );
        m.set("extra", 2.0);
        assert_eq!(m, fresh());
        m.set("cut", 3.0);
        assert_eq!(values(&m)[1], "110 平方毫米");
        assert_eq!(values(&m)[3], "58 套（多 31 套）");
        m.set("bond", 0.0);
        assert_eq!(values(&m)[3], "49 套（少 9 套）");
        super::super::tests::clean(&m, 1);
        let seen = m.seen();
        assert_eq!(
            seen[0],
            "切成 8 塊、互連多占 10 %、每平方公分 0.1 個缺陷、一塊裝上去成功 97 %"
        );
        assert_eq!(seen[1], "結果 湊出 63 套，裝好剩 49 套");
        let before = values(&m);
        m.set("again", 0.0);
        assert_ne!(values(&m)[2], before[2]);
        let mut again = fresh();
        again.load(&m.save());
        assert_eq!(again.save(), m.save());
        assert_eq!(again.seen()[0], seen[0]);
        let odd = json!({"cut": 3, "density": 1, "extra": 7, "bond": "99", "seed": 0});
        assert_eq!(Wafer::new(&odd), Wafer::new(&json!({})));
        let none = at(0.5, 1, 10, 97.0, 4);
        assert_eq!(none.headline([64, 0, 0, 0]), "一套都湊不出來");
        assert_eq!(at(0.1, 1, 10, 99.0, 9999).seed, 9999);
        let mut last = Math::new("wafer", &json!({"seed": 9999})).unwrap();
        last.set("again", 0.0);
        assert_eq!(last.save()["seed"], 1);
    }

    // mutation：字出界或疊在一起、塊畫出晶圓外、窄的時候塊小到沒有寬 → 紅
    #[test]
    fn 畫在畫面裡() {
        for n in PIECES {
            for w in [328.0, 640.0, 800.0] {
                let s = at(0.5, n, 20, 99.0, 1);
                let h = s.height(0, w);
                let out = s.prims(0, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                super::super::tests::apart(&out, w, h);
                let top = HEAD + 10.0;
                for p in &out[1..] {
                    if let Prim::Rect {
                        x, y, w: bw, h: bh, ..
                    } = p
                    {
                        assert!(*bw > 3.0 && *bh > 3.0);
                        assert!(*x >= SIDE && x + bw <= w - SIDE, "{x} {bw} {w}");
                        assert!(*y >= top && y + bh <= h - FOOT, "{y} {bh} {h}");
                    }
                }
            }
        }
    }

    /// 看樣子：NOOK_WAFER_SVG=<資料夾> cargo test -p nook-draw 畫晶圓樣張 -- --ignored
    #[test]
    #[ignore]
    fn 畫晶圓樣張() {
        use qt_chart::render::svg::{svg, Layer};
        let Some(dir) = std::env::var_os("NOOK_WAFER_SVG") else {
            return;
        };
        let light = WaveColors {
            c: crate::stats::Colors {
                bg: 0xfcfaf6,
                fg: 0x2c2a27,
                muted: 0x77726a,
                line: 0xe4ded3,
                accent: 0x8f5a2b,
            },
            ..crate::chip_theme::WAVE
        };
        for (name, theme) in [("dark", crate::chip_theme::WAVE), ("light", light)] {
            for (cut, w) in [(1, 720.0), (1, 328.0), (8, 720.0), (16, 328.0)] {
                let s = at(0.1, cut, 10, 99.0, 1);
                let (p, h) = (s.prims(0, w, &theme, &FixedWidthMeasurer), s.height(0, w));
                let layer = Layer {
                    origin: (0.0, 0.0),
                    clip: (0.0, 0.0, w, h),
                    prims: &p,
                };
                let s = svg(w, h, 1.0, &css(theme.c.bg), &[layer]);
                let file = std::path::Path::new(&dir).join(format!("{name}-{cut}-{w}.svg"));
                std::fs::write(file, s).unwrap();
            }
        }
    }
}
