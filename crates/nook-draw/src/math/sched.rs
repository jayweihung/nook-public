//! 學習率排程和梯度裁剪（math-17）：暖身再餘弦退火的整條曲線；梯度超過半徑 c 就縮到圓上。
use super::deriv::Axes;
use super::*;

const WARM_MAX: f64 = 500.0;
const TOTAL_LO: f64 = 200.0;
const TOTAL_HI: f64 = 2000.0;
const MAX_LO: f64 = -5.0;
const MAX_HI: f64 = -1.0;
const MIN_LO: f64 = -6.0;
const MIN_HI: f64 = -2.0;
const REACH: f64 = 6.0;
const C_LO: f64 = 0.5;
const C_HI: f64 = 5.0;
const PLOT_H: f64 = 230.0;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Sched {
    warm: f64,
    total: f64,
    max: f64,
    min: f64,
    at: f64,
    g: [f64; 2],
    c: f64,
    /// 正在拖的：曲線上的游標或箭頭
    grab: bool,
}

/// 百萬分之一以下的尾巴抹掉（對數滑桿換回來的）
fn tidy(v: f64) -> f64 {
    (v * 1e7).round() / 1e7
}

/// 學習率寫出來的樣子；太小的用指數，不寫成 0
fn rate(v: f64) -> String {
    if v > 0.0 && v < 1e-5 {
        format!("{v:.1e}")
    } else {
        num(v, 6)
    }
}

fn side(w: f64) -> f64 {
    w.min(360.0)
}

fn plane(w: f64) -> Plane {
    Plane::new(w, side(w), REACH)
}

impl Sched {
    pub(super) fn new() -> Sched {
        Sched {
            warm: 100.0,
            total: 1000.0,
            max: 1e-3,
            min: 1e-4,
            at: 50.0,
            g: [3.0, 4.0],
            c: 1.0,
            grab: false,
        }
    }

    fn lr(&self, step: f64) -> f64 {
        if step < self.warm {
            self.max * step / self.warm
        } else if step >= self.total {
            self.min
        } else {
            let done = (step - self.warm) / (self.total - self.warm);
            self.min + (self.max - self.min) * 0.5 * (1.0 + (std::f64::consts::PI * done).cos())
        }
    }

    fn stage(&self) -> &'static str {
        if self.at < self.warm {
            "暖身：直線往上"
        } else if self.at >= self.total {
            "走完了：停在最小值"
        } else {
            "餘弦退火：慢慢降"
        }
    }

    fn length(&self) -> f64 {
        self.g[0].hypot(self.g[1])
    }

    fn clipped(&self) -> [f64; 2] {
        let k = (self.c / self.length().max(f64::MIN_POSITIVE)).min(1.0);
        self.g.map(|x| x * k)
    }

    fn axes(&self, w: f64) -> Axes {
        let top = self.max.max(self.min) * 1.15;
        Axes::new(w, PLOT_H, (0.0, self.total), (0.0, top))
    }

    fn draw_curve(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let a = self.axes(w);
        let top = self.max.max(self.min) * 1.15;
        let (zx, zy) = a.at(0.0, 0.0);
        let (ex, _) = a.at(self.total, 0.0);
        segment(out, (zx, zy), (ex, zy), c.c.muted, 1.0, false);
        let pts: Vec<(f64, f64)> = (0..=200)
            .map(|i| {
                let s = self.total * f64::from(i) / 200.0;
                (s, self.lr(s))
            })
            .chain([(self.warm, self.lr(self.warm))])
            .collect();
        let mut pts = pts;
        pts.sort_by(|a, b| a.0.total_cmp(&b.0));
        a.path(out, &pts, c.c.accent, 2.5, false);
        if self.warm > 0.0 {
            let (x, y) = a.at(self.warm, 0.0);
            let (_, up) = a.at(0.0, top);
            segment(out, (x, y), (x, up), c.c.line, 1.0, true);
            let label = format!("暖身到 {}", num(self.warm, 0));
            // 靠右邊時字寫在線的左側，才不會切掉
            let (lx, align) = if x + 90.0 > w {
                (x - 4.0, TextAlign::Right)
            } else {
                (x + 4.0, TextAlign::Left)
            };
            text(out, label, lx, up + 8.0, c.c.muted, align);
        }
        let (x, y) = a.at(self.at, self.lr(self.at));
        segment(out, (x, y), (x, zy), c.x, 1.0, true);
        dot_at(out, x, y, 6.0, c.x);
        let said = format!("第 {} 步：{}", num(self.at, 0), rate(self.lr(self.at)));
        let room = 78.0;
        let lx = x.clamp(room, (w - room).max(room));
        text(
            out,
            said,
            lx,
            (y - 14.0).max(10.0),
            c.c.fg,
            TextAlign::Center,
        );
        text(out, "0", zx, zy + 13.0, c.c.muted, TextAlign::Center);
        let end = format!("第 {} 步", num(self.total, 0));
        text(out, end, ex, zy + 13.0, c.c.muted, TextAlign::Right);
    }

    fn draw_clip(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let p = plane(w);
        p.grid(out, c);
        let origin = p.at([0.0, 0.0]);
        let r = self.c * p.unit;
        out.push(Prim::Stroke {
            path: vec![
                PathOp::MoveTo(origin.0 + r, origin.1),
                PathOp::Arc(origin.0, origin.1, r, 0.0, std::f64::consts::TAU, false),
                PathOp::Close,
            ],
            color: css(c.z),
            width: 1.5,
            dash: vec![5.0, 4.0],
            cap: LineCap::Round,
        });
        let over = self.length() > self.c;
        let tip = p.at(self.g);
        let tone = if over {
            mix(c.c.bg, c.x, 0.7)
        } else {
            c.c.accent
        };
        arrow(out, origin, tip, tone, 3.0, over);
        if over {
            arrow(out, origin, p.at(self.clipped()), c.c.accent, 4.0, false);
        }
        out.push(Prim::Stroke {
            path: vec![
                PathOp::MoveTo(tip.0 + 9.0, tip.1),
                PathOp::Arc(tip.0, tip.1, 9.0, 0.0, std::f64::consts::TAU, false),
                PathOp::Close,
            ],
            color: css(c.c.fg),
            width: 1.5,
            dash: Vec::new(),
            cap: LineCap::Butt,
        });
        let name = format!("g ({}, {})", num(self.g[0], 1), num(self.g[1], 1));
        let lx = tip.0.clamp(50.0, (w - 50.0).max(50.0));
        let ly = if tip.1 < 30.0 {
            tip.1 + 18.0
        } else {
            tip.1 - 18.0
        };
        text(out, name, lx, ly, c.c.fg, TextAlign::Center);
        let limit = format!("虛線圓：c＝{}", num(self.c, 1));
        text(out, limit, 8.0, 12.0, c.c.muted, TextAlign::Left);
    }

    fn pair(v: [f64; 2]) -> String {
        format!("({}, {})", num(v[0], 2), num(v[1], 2))
    }
}

impl Panel for Sched {
    fn parts(&self) -> Vec<Part> {
        let slide = |key: &str, label: &str, lo, hi, step, v: f64, text: String| Knob::Slide {
            key: key.into(),
            label: label.into(),
            lo,
            hi,
            step,
            v,
            text,
        };
        let over = self.length() > self.c;
        vec![
            Part {
                knobs: vec![
                    slide(
                        "at",
                        "看第幾步",
                        0.0,
                        self.total,
                        10.0,
                        self.at,
                        num(self.at, 0),
                    ),
                    slide(
                        "warm",
                        "暖身步數",
                        0.0,
                        WARM_MAX,
                        10.0,
                        self.warm,
                        num(self.warm, 0),
                    ),
                    slide(
                        "total",
                        "總步數",
                        TOTAL_LO,
                        TOTAL_HI,
                        50.0,
                        self.total,
                        num(self.total, 0),
                    ),
                    slide(
                        "max",
                        "最大學習率",
                        MAX_LO,
                        MAX_HI,
                        0.01,
                        self.max.log10(),
                        rate(self.max),
                    ),
                    slide(
                        "min",
                        "最小學習率",
                        MIN_LO,
                        MIN_HI,
                        0.01,
                        self.min.log10(),
                        rate(self.min),
                    ),
                ],
                lines: vec![
                    line("這一步的學習率", rate(self.lr(self.at)), Tone::Good),
                    line("現在在", self.stage(), Tone::Plain),
                ],
            },
            Part {
                knobs: vec![
                    slide(
                        "gx",
                        "g 的 x",
                        -REACH,
                        REACH,
                        0.1,
                        self.g[0],
                        num(self.g[0], 1),
                    ),
                    slide(
                        "gy",
                        "g 的 y",
                        -REACH,
                        REACH,
                        0.1,
                        self.g[1],
                        num(self.g[1], 1),
                    ),
                    slide("c", "上限 c", C_LO, C_HI, 0.1, self.c, num(self.c, 1)),
                ],
                lines: vec![
                    line("梯度長度", num(self.length(), 2), Tone::Plain),
                    if over {
                        line("超過 c，縮成", Sched::pair(self.clipped()), Tone::Good)
                    } else {
                        line("沒超過 c，照原樣", Sched::pair(self.g), Tone::Plain)
                    },
                    line("方向", "不變", Tone::Plain),
                ],
            },
        ]
    }

    fn height(&self, part: usize, w: f64) -> f64 {
        match part {
            0 => PLOT_H,
            _ => side(w),
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => self.draw_curve(w, c, &mut out),
            1 => self.draw_clip(w, c, &mut out),
            _ => {}
        }
        out
    }

    fn down(&mut self, part: usize, w: f64, x: f64, y: f64) -> bool {
        self.grab = match part {
            // 游標那一點抓得到；圖上別的地方要能捲頁面，點一下跳過去走 tap
            0 => {
                let (cx, cy) = self.axes(w).at(self.at, self.lr(self.at));
                (cx - x).hypot(cy - y) <= GRAB
            }
            1 => near(&[plane(w).at(self.g)], x, y).is_some(),
            _ => false,
        };
        self.grab
    }

    fn tap(&mut self, part: usize, w: f64, x: f64, _y: f64) {
        if part == 0 {
            self.set("at", self.axes(w).back(x));
        }
    }

    fn drag(&mut self, part: usize, w: f64, x: f64, y: f64) {
        if !self.grab {
            return;
        }
        if part == 0 {
            self.set("at", self.axes(w).back(x));
        } else {
            let g = plane(w).back(x, y);
            self.set("gx", g[0]);
            self.set("gy", g[1]);
        }
    }

    fn up(&mut self) {
        self.grab = false;
    }

    fn set(&mut self, key: &str, v: f64) {
        let step10 = |v: f64| (v / 10.0).round() * 10.0;
        let tenth = |v: f64| (v * 10.0).round() / 10.0;
        match key {
            "at" => self.at = step10(v).clamp(0.0, self.total),
            "warm" => self.warm = step10(v).clamp(0.0, WARM_MAX.min(self.total)),
            "total" => {
                self.total = step10(v).clamp(TOTAL_LO, TOTAL_HI);
                self.warm = self.warm.min(self.total);
                self.at = self.at.min(self.total);
            }
            // 最小不能比最大大，曲線才是往下走
            "max" => {
                self.max = tidy(10f64.powf(v.clamp(MAX_LO, MAX_HI)));
                self.min = self.min.min(self.max);
            }
            "min" => self.min = tidy(10f64.powf(v.clamp(MIN_LO, MIN_HI))).min(self.max),
            "gx" => self.g[0] = tenth(v).clamp(-REACH, REACH),
            "gy" => self.g[1] = tenth(v).clamp(-REACH, REACH),
            "c" => self.c = tenth(v).clamp(C_LO, C_HI),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({
            "warm": self.warm, "total": self.total, "max": self.max, "min": self.min,
            "at": self.at, "g": self.g, "c": self.c,
        })
    }

    fn load(&mut self, v: &Value) {
        // total 先放，warm 和 at 才夾得對
        for key in ["total", "warm", "at", "c"] {
            if let Some(x) = v[key].as_f64() {
                self.set(key, x);
            }
        }
        for key in ["max", "min"] {
            if let Some(x) = v[key].as_f64().filter(|&x| x > 0.0) {
                self.set(key, x.log10());
            }
        }
        if let Some(g) = pair(&v["g"]) {
            self.g = g;
        }
    }

    fn seen(&self) -> Vec<String> {
        vec![
            format!(
                "排程：暖身 {} 步、共 {} 步、最大 {}、最小 {}；第 {} 步的學習率 {}",
                num(self.warm, 0),
                num(self.total, 0),
                rate(self.max),
                rate(self.min),
                num(self.at, 0),
                rate(self.lr(self.at))
            ),
            format!(
                "梯度 {}，長度 {}，上限 c＝{}，裁切後 {}",
                Sched::pair(self.g),
                num(self.length(), 2),
                num(self.c, 1),
                Sched::pair(self.clipped())
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::clean;
    use super::*;

    fn new() -> Math {
        Math::new("sched", &Value::Null).unwrap()
    }

    #[test]
    fn min_never_exceeds_max() {
        let mut m = new();
        m.set("min", -2.0);
        assert_eq!(m.save()["min"], json!(0.001));
        m.set("max", -5.0);
        assert_eq!(m.save()["min"], m.save()["max"]);
    }

    #[test]
    fn lesson_numbers() {
        let mut m = new();
        assert_eq!(m.parts()[0].lines[0].value, "0.0005");
        m.set("at", 550.0);
        assert_eq!(m.parts()[0].lines[0].value, "0.00055");
        assert_eq!(m.parts()[1].lines[1].value, "(0.6, 0.8)");
    }

    #[test]
    fn drag_the_cursor_and_the_arrow() {
        let mut m = new();
        let w = 330.0;
        let s = Sched::new();
        let (x, y) = s.axes(w).at(50.0, s.lr(50.0));
        assert!(m.down(0, w, x, y));
        m.drag(0, w, 9999.0, 0.0);
        m.up();
        assert_eq!(m.save()["at"], json!(1000.0));
        let tip = plane(w).at([3.0, 4.0]);
        assert!(m.down(1, w, tip.0, tip.1));
        m.drag(1, w, 9999.0, -9999.0);
        m.up();
        assert_eq!(m.save()["g"], json!([6.0, 6.0]));
    }

    #[test]
    fn extremes_stay_readable_and_state_returns() {
        let mut m = new();
        for (key, v) in [
            ("warm", 500.0),
            ("total", 200.0),
            ("max", -5.0),
            ("min", -2.0),
        ] {
            m.set(key, v);
        }
        m.set("gx", 0.0);
        m.set("gy", 0.0);
        clean(&m, 2);
        let mut n = new();
        n.load(&m.save());
        assert_eq!(n.save(), m.save());
    }
}
