//! 梯度（math-06）：等高線上拖一點看梯度箭頭、轉方向看那個方向的變化率。梯度下降那課共用曲面和等高線。
use super::*;

/// 平面四邊到 ±REACH
pub(super) const REACH: f64 = 3.0;
/// 等高線取樣的格數
const GRID: usize = 60;
const LEVELS: usize = 12;
/// 方向箭頭的長度（平面單位）
const ARM: f64 = 1.0;
/// 梯度箭頭最長畫這麼長；圖也往外多畫這麼多，點在哪裡箭頭都在圖裡
const LONGEST: f64 = 1.2;
/// 拖方向時，離梯度方向或垂直這麼近就吸過去（度）
const SNAP_DEG: f64 = 3.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Surface {
    Valley(f64),
    Bowl,
    Saddle,
    Bent,
}

impl Surface {
    pub(super) fn f(self, [x, y]: [f64; 2]) -> f64 {
        match self {
            Surface::Valley(a) => x * x + a * y * y,
            Surface::Bowl => x * x + y * y,
            Surface::Saddle => x * x - y * y,
            Surface::Bent => (1.0 - x).powi(2) + 5.0 * (y - x * x).powi(2),
        }
    }

    pub(super) fn grad(self, [x, y]: [f64; 2]) -> [f64; 2] {
        match self {
            Surface::Valley(a) => [2.0 * x, 2.0 * a * y],
            Surface::Bowl => [2.0 * x, 2.0 * y],
            Surface::Saddle => [2.0 * x, -2.0 * y],
            Surface::Bent => [
                -2.0 * (1.0 - x) - 20.0 * x * (y - x * x),
                10.0 * (y - x * x),
            ],
        }
    }

    pub(super) fn formula(self) -> String {
        match self {
            Surface::Valley(a) => format!("x²+{}y²", num(a, 0)),
            Surface::Bowl => "圓碗 x²+y²".into(),
            Surface::Saddle => "鞍點 x²−y²".into(),
            Surface::Bent => "彎谷 (1−x)²+5(y−x²)²".into(),
        }
    }

    /// 高度是 `level` 的那條線（marching squares），接在 `path` 後面
    fn trace(self, p: &Plane, v: &[f64], level: f64, path: &mut Vec<PathOp>) {
        let at = |i: usize| -p.ext + 2.0 * p.ext * i as f64 / GRID as f64;
        for j in 0..GRID {
            for i in 0..GRID {
                // 四個角照順時針
                let corner = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)];
                let mut cut = [(0.0, 0.0); 4];
                let mut n = 0;
                for k in 0..4 {
                    let (a, b) = (corner[k], corner[(k + 1) % 4]);
                    let va = v[a.1 * (GRID + 1) + a.0] - level;
                    let vb = v[b.1 * (GRID + 1) + b.0] - level;
                    if (va > 0.0) != (vb > 0.0) {
                        let t = va / (va - vb);
                        cut[n] = p.at([
                            at(a.0) + (at(b.0) - at(a.0)) * t,
                            at(a.1) + (at(b.1) - at(a.1)) * t,
                        ]);
                        n += 1;
                    }
                }
                for pair in cut[..n].as_chunks::<2>().0 {
                    path.push(PathOp::MoveTo(pair[0].0, pair[0].1));
                    path.push(PathOp::LineTo(pair[1].0, pair[1].1));
                }
            }
        }
    }

    /// 座標軸、等高線；`through` 有給就把過那一點的那條加粗
    pub(super) fn draw(
        self,
        p: &Plane,
        through: Option<[f64; 2]>,
        c: &WaveColors,
        out: &mut Vec<Prim>,
    ) {
        p.grid(out, c);
        let at = |i: usize| -p.ext + 2.0 * p.ext * i as f64 / GRID as f64;
        let v: Vec<f64> = (0..(GRID + 1) * (GRID + 1))
            .map(|i| self.f([at(i % (GRID + 1)), at(i / (GRID + 1))]))
            .collect();
        // 照分位數取高度：哪一種曲面線都分得開
        let mut sorted = v.clone();
        sorted.sort_by(f64::total_cmp);
        let mut path = Vec::new();
        for k in 1..LEVELS {
            let level = sorted[k * (sorted.len() - 1) / LEVELS];
            self.trace(p, &v, level, &mut path);
        }
        let stroke = |path, color: u32, width| Prim::Stroke {
            path,
            color: css(color),
            width,
            dash: Vec::new(),
            cap: LineCap::Round,
        };
        out.push(stroke(path, mix(c.c.bg, c.c.accent, 0.55), 1.0));
        if let Some(q) = through {
            let mut path = Vec::new();
            self.trace(p, &v, self.f(q), &mut path);
            out.push(stroke(path, c.c.accent, 2.5));
        }
    }
}

const PICKS: [Surface; 4] = [
    Surface::Valley(3.0),
    Surface::Bowl,
    Surface::Saddle,
    Surface::Bent,
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Grab {
    Point,
    Dir,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Grad {
    f: usize,
    at: [f64; 2],
    /// 第二段的方向（度，逆時針從右邊起）
    dir: f64,
    grab: Option<Grab>,
}

fn plot_h(w: f64) -> f64 {
    w.min(360.0)
}

fn plane(w: f64) -> Plane {
    Plane::new(w, plot_h(w), REACH + LONGEST)
}

fn snap(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

impl Grad {
    pub(super) fn new() -> Grad {
        // 課裡的題目：x²+3y² 在 (1, 1)
        Grad {
            f: 0,
            at: [1.0, 1.0],
            dir: 0.0,
            grab: None,
        }
    }

    fn surface(&self) -> Surface {
        PICKS[self.f]
    }

    fn g(&self) -> [f64; 2] {
        self.surface().grad(self.at)
    }

    fn len(&self) -> f64 {
        let g = self.g();
        g[0].hypot(g[1])
    }

    /// 梯度的方向（度）
    fn angle(&self) -> f64 {
        let g = self.g();
        g[1].atan2(g[0]).to_degrees()
    }

    fn unit(&self) -> [f64; 2] {
        let r = self.dir.to_radians();
        [r.cos(), r.sin()]
    }

    fn rate(&self) -> f64 {
        dot(&self.g(), &self.unit())
    }

    /// 方向跟梯度差幾度（0 到 180）
    fn off(&self) -> f64 {
        ((self.dir - self.angle() + 540.0).rem_euclid(360.0) - 180.0).abs()
    }

    fn verdict(&self) -> (String, Tone) {
        let off = self.off();
        let rate = num(self.rate(), 2);
        if self.len() < 1e-9 {
            ("這裡是平的，哪個方向都是 0".into(), Tone::Plain)
        } else if rate == "0" {
            // 寫出來是 0 才說垂直，跟圖下面的數字一致
            ("0（垂直：沿著等高線）".into(), Tone::Plain)
        } else if off < 1.0 {
            (format!("{rate}（和梯度同向，最大）"), Tone::Good)
        } else if off > 179.0 {
            (format!("{rate}（和梯度反向，下坡最快）"), Tone::Good)
        } else {
            (rate, Tone::Plain)
        }
    }

    fn tip(&self, p: &Plane) -> (f64, f64) {
        let u = self.unit();
        p.at([self.at[0] + u[0] * ARM, self.at[1] + u[1] * ARM])
    }

    /// 梯度箭頭的尖端；太長的畫短一點，真的長度寫在旁邊。平的 → None
    fn head(&self, p: &Plane) -> Option<(f64, f64)> {
        let g = self.g();
        let len = self.len();
        (len > 1e-9).then(|| {
            let k = (len * 0.25).min(LONGEST) / len;
            p.at([self.at[0] + g[0] * k, self.at[1] + g[1] * k])
        })
    }

    fn draw_gradient(&self, p: &Plane, c: &WaveColors, out: &mut Vec<Prim>) {
        let from = p.at(self.at);
        if let Some(to) = self.head(p) {
            arrow(out, from, to, c.x, 3.0, false);
        }
        dot_at(out, from.0, from.1, 6.0, c.c.fg);
    }

    fn caption(&self) -> String {
        let g = self.g();
        format!(
            "梯度 ({}, {})　長 {}",
            num(g[0], 2),
            num(g[1], 2),
            num(self.len(), 2)
        )
    }

    fn move_to(&mut self, p: [f64; 2]) {
        self.at = p.map(|v| snap(v.clamp(-REACH, REACH)));
    }
}

impl Panel for Grad {
    fn parts(&self) -> Vec<Part> {
        let pick = Knob::Pick {
            key: "f".into(),
            label: "曲面".into(),
            options: PICKS.iter().map(|s| s.formula()).collect(),
            at: self.f,
        };
        let slide = |key: &str, v: f64| Knob::Slide {
            key: key.into(),
            label: key.into(),
            lo: -REACH,
            hi: REACH,
            step: 0.1,
            v,
            text: num(v, 1),
        };
        let g = self.g();
        let (rate, tone) = self.verdict();
        vec![
            Part {
                knobs: vec![pick, slide("x", self.at[0]), slide("y", self.at[1])],
                lines: vec![
                    line("高度 f", num(self.surface().f(self.at), 2), Tone::Plain),
                    line(
                        "梯度",
                        format!("({}, {})", num(g[0], 2), num(g[1], 2)),
                        Tone::Plain,
                    ),
                    line("長度", num(self.len(), 2), Tone::Plain),
                ],
            },
            Part {
                knobs: vec![Knob::Slide {
                    key: "dir".into(),
                    label: "方向".into(),
                    lo: 0.0,
                    hi: 360.0,
                    step: 1.0,
                    v: self.dir,
                    text: format!("{}°", num(self.dir, 0)),
                }],
                lines: vec![
                    line("變化率 ∇f·u", rate, tone),
                    line("最大可以到", num(self.len(), 2), Tone::Plain),
                ],
            },
        ]
    }

    fn height(&self, part: usize, w: f64) -> f64 {
        match part {
            0 => plot_h(w),
            _ => plot_h(w) + 44.0,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        let p = plane(w);
        self.surface().draw(&p, Some(self.at), c, &mut out);
        if part == 1 {
            let tip = self.tip(&p);
            arrow(&mut out, p.at(self.at), tip, c.z, 3.0, false);
            dot_at(&mut out, tip.0, tip.1, 7.0, c.z);
        }
        self.draw_gradient(&p, c, &mut out);
        let h = plot_h(w);
        // 放在圖的下緣，不蓋到上面的刻度；字底下墊一塊，壓在線上也讀得到
        fill(&mut out, 0.0, h - 15.0, w, 15.0, c.c.bg);
        text(&mut out, self.caption(), 8.0, h - 7.0, c.x, TextAlign::Left);
        if part == 1 {
            // 中間是 0，往右上坡、往左下坡；滿格＝梯度的長度
            let (mid, half) = (w / 2.0, w / 2.0 - 16.0);
            let share = if self.len() > 1e-9 {
                self.rate() / self.len()
            } else {
                0.0
            };
            let end = mid + half * share;
            frame(&mut out, mid - half, h + 4.0, half * 2.0, 14.0, c.c.line);
            fill(
                &mut out,
                mid.min(end),
                h + 4.0,
                (end - mid).abs(),
                14.0,
                c.z,
            );
            segment(&mut out, (mid, h), (mid, h + 22.0), c.c.muted, 1.0, false);
            let label = format!("這個方向的變化率 {}", num(self.rate(), 2));
            text(&mut out, label, mid, h + 32.0, c.c.fg, TextAlign::Center);
        }
        out
    }

    fn tap(&mut self, part: usize, w: f64, x: f64, y: f64) {
        // 第一段點哪裡就看哪裡
        if part == 0 && y <= plot_h(w) {
            self.move_to(plane(w).back(x, y));
        }
    }

    fn down(&mut self, part: usize, w: f64, x: f64, y: f64) -> bool {
        let p = plane(w);
        let mut pts = vec![p.at(self.at)];
        if part == 1 {
            pts.push(self.tip(&p));
        }
        self.grab = near(&pts, x, y).map(|i| [Grab::Point, Grab::Dir][i]);
        self.grab.is_some()
    }

    fn drag(&mut self, _part: usize, w: f64, x: f64, y: f64) {
        let to = plane(w).back(x, y);
        match self.grab {
            Some(Grab::Point) => self.move_to(to),
            Some(Grab::Dir) => {
                let (dx, dy) = (to[0] - self.at[0], to[1] - self.at[1]);
                if dx == 0.0 && dy == 0.0 {
                    return;
                }
                self.dir = dy.atan2(dx).to_degrees().rem_euclid(360.0).round();
                if self.len() > 1e-9 {
                    let angle = self.angle();
                    for turn in [0.0, 90.0, 180.0, 270.0] {
                        let target = (angle + turn).rem_euclid(360.0);
                        if ((self.dir - target + 540.0).rem_euclid(360.0) - 180.0).abs() <= SNAP_DEG
                        {
                            self.dir = target;
                        }
                    }
                }
            }
            None => {}
        }
    }

    fn up(&mut self) {
        self.grab = None;
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "f" => self.f = v.round().clamp(0.0, (PICKS.len() - 1) as f64) as usize,
            "x" => self.at[0] = v.clamp(-REACH, REACH),
            "y" => self.at[1] = v.clamp(-REACH, REACH),
            "dir" => self.dir = v.clamp(0.0, 360.0),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({ "f": self.f, "x": self.at[0], "y": self.at[1], "dir": self.dir })
    }

    fn load(&mut self, v: &Value) {
        for key in ["f", "x", "y", "dir"] {
            if let Some(x) = v[key].as_f64() {
                self.set(key, x);
            }
        }
    }

    fn seen(&self) -> Vec<String> {
        vec![
            format!(
                "{} 在 ({}, {})：{}",
                self.surface().formula(),
                num(self.at[0], 1),
                num(self.at[1], 1),
                self.caption()
            ),
            format!("方向 {}°：變化率 {}", num(self.dir, 0), self.verdict().0),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    fn new() -> Math {
        Math::new("grad", &Value::Null).unwrap()
    }

    fn value(m: &Math, part: usize, i: usize) -> String {
        m.parts()[part].lines[i].value.clone()
    }

    #[test]
    fn quiz_numbers() {
        let m = new();
        assert_eq!(value(&m, 0, 1), "(2, 6)");
        assert_eq!(value(&m, 0, 2), "6.32");
    }

    #[test]
    fn gradients_match_the_surfaces() {
        let h = 1e-6;
        for s in PICKS {
            for p in [[1.0, 1.0], [-2.0, 0.5], [0.3, -1.7]] {
                let g = s.grad(p);
                let dx = (s.f([p[0] + h, p[1]]) - s.f([p[0] - h, p[1]])) / (2.0 * h);
                let dy = (s.f([p[0], p[1] + h]) - s.f([p[0], p[1] - h])) / (2.0 * h);
                assert!(
                    (g[0] - dx).abs() < 1e-4 && (g[1] - dy).abs() < 1e-4,
                    "{s:?}"
                );
            }
        }
    }

    #[test]
    fn drag_the_direction_snaps_to_gradient_and_contour() {
        let mut m = new();
        let w = 330.0;
        let p = plane(w);
        let (x, y) = p.at([1.0 + ARM, 1.0]);
        assert!(m.down(1, w, x, y));
        // 梯度在 71.57°；拖到 70° 和 162° 附近
        let (x, y) = p.at([1.0 + 0.342, 1.0 + 0.94]);
        m.drag(1, w, x, y);
        assert_eq!(m.parts()[1].lines[0].tone, Tone::Good);
        assert!(value(&m, 1, 0).starts_with("6.32"));
        let (x, y) = p.at([1.0 - 0.951, 1.0 + 0.309]);
        m.drag(1, w, x, y);
        m.up();
        assert_eq!(value(&m, 1, 0), "0（垂直：沿著等高線）");
    }

    #[test]
    fn arrows_and_handle_stay_inside_the_plot() {
        let mut g = Grad::new();
        for w in [330.0, 800.0] {
            let (p, h) = (plane(w), plot_h(w));
            // 下緣 15px 是寫梯度的那行
            let inside =
                |(x, y): (f64, f64)| (0.0..=w).contains(&x) && (0.0..=h - 15.0).contains(&y);
            for f in 0..4 {
                g.f = f;
                for x in [-REACH, 0.0, REACH] {
                    for y in [-REACH, 0.0, REACH] {
                        g.at = [x, y];
                        assert!(g.head(&p).is_none_or(inside), "{f} {x} {y}");
                        for dir in 0..8 {
                            g.dir = f64::from(dir) * 45.0;
                            assert!(inside(g.tip(&p)), "{f} {x} {y} {dir}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn nearly_perpendicular_shows_the_real_rate() {
        let mut m = new();
        m.set("dir", 162.0);
        assert_eq!(value(&m, 1, 0), "-0.05");
        m.set("f", 3.0);
        m.set("x", 3.0);
        m.set("y", 3.0);
        m.set("dir", 80.0);
        assert_eq!(value(&m, 1, 0), "4.12");
    }

    #[test]
    fn every_surface_draws_and_saves() {
        let mut m = new();
        for f in 0..4 {
            m.set("f", f64::from(f));
            for (x, y) in [(0.0, 0.0), (3.0, -3.0), (1.0, 1.0)] {
                m.set("x", x);
                m.set("y", y);
                for w in [330.0, 800.0] {
                    for part in 0..2 {
                        let p = m.prims(part, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                        let all = format!("{p:?}");
                        assert!(!all.contains("NaN") && !all.contains("inf"), "{f} {x} {y}");
                    }
                }
            }
        }
        m.tap(0, 330.0, 165.0, 165.0);
        assert_eq!(value(&m, 0, 1), "(-2, 0)");
        let mut n = new();
        n.load(&m.save());
        assert_eq!(n.save(), m.save());
    }
}
