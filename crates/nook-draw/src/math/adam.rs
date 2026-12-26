//! AdamW（math-16）：狹長谷上 GD、動量、Adam 三條路；梯度放大 1000 倍；偏差修正管前 10 步的步長。
use super::grad::Surface;
use super::*;

const SURFACE: Surface = Surface::Valley(10.0);
const REACH: f64 = 4.0;
const START: [f64; 2] = [3.0, 1.0];
const STEPS: usize = 100;
const EPS: f64 = 1e-8;
const LR_LO: f64 = -3.0;
const LR_HI: f64 = 0.0;
const SCALES: [f64; 2] = [1.0, 1000.0];
const NAMES: [&str; 3] = ["GD", "動量", "Adam"];
/// 第三段固定的學習率和步數；梯度每步都是 1
const FIX_LR: f64 = 0.001;
const FIRST: usize = 10;
const SIDE: f64 = 10.0;
const LEGEND: f64 = 24.0;
const BARS_BASE: f64 = 190.0;
const BARS_H: f64 = 140.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Adam {
    lr: f64,
    b1: f64,
    b2: f64,
    scale: usize,
    /// 有沒有偏差修正
    fix: bool,
}

/// 走過的點；衝出框外就停在框邊，回第幾步
fn walk(method: usize, a: &Adam, scale: f64) -> (Vec<[f64; 2]>, Option<usize>) {
    let mut p = START;
    let mut path = vec![p];
    let (mut m, mut v) = ([0.0f64; 2], [0.0f64; 2]);
    for t in 1..=STEPS {
        let g = SURFACE.grad(p).map(|g| g * scale);
        let step: [f64; 2] = std::array::from_fn(|i| match method {
            0 => a.lr * g[i],
            1 => {
                m[i] = a.b1 * m[i] + g[i];
                a.lr * m[i]
            }
            _ => {
                m[i] = a.b1 * m[i] + (1.0 - a.b1) * g[i];
                v[i] = a.b2 * v[i] + (1.0 - a.b2) * g[i] * g[i];
                let mh = m[i] / (1.0 - a.b1.powi(t as i32));
                let vh = v[i] / (1.0 - a.b2.powi(t as i32));
                a.lr * mh / (vh.sqrt() + EPS)
            }
        });
        let next = [p[0] - step[0], p[1] - step[1]];
        if next.iter().all(|x| x.abs() <= REACH) {
            p = next;
            path.push(p);
            continue;
        }
        // 這一步跟框邊的交點
        let cut = (0..2)
            .filter(|&i| next[i].abs() > REACH)
            .map(|i| (REACH.copysign(next[i]) - p[i]) / (next[i] - p[i]))
            .fold(1.0, f64::min);
        if cut.is_finite() {
            path.push([p[0] + (next[0] - p[0]) * cut, p[1] + (next[1] - p[1]) * cut]);
        }
        return (path, Some(t));
    }
    (path, None)
}

/// 梯度固定是 1 時第 `t` 步走多遠
fn length(t: usize, b1: f64, b2: f64, fix: bool) -> f64 {
    let (m, v) = (1.0 - b1.powi(t as i32), 1.0 - b2.powi(t as i32));
    if fix {
        // 梯度固定是 1：修正後的 m̂、v̂ 每步都剛好是 1
        FIX_LR / (1.0 + EPS)
    } else {
        FIX_LR * m / (v.sqrt() + EPS)
    }
}

fn said(method: usize, a: &Adam, scale: f64) -> Line {
    let (path, out) = walk(method, a, scale);
    match out {
        Some(k) => line(NAMES[method], format!("第 {k} 步衝出框外"), Tone::Bad),
        None => {
            let loss = SURFACE.f(path[path.len() - 1]);
            let tone = if loss < 0.01 { Tone::Good } else { Tone::Plain };
            let value = format!("走 {STEPS} 步，loss {}", num(loss, 4));
            line(NAMES[method], value, tone)
        }
    }
}

fn plot_h(w: f64) -> f64 {
    w.min(360.0)
}

fn colors(c: &WaveColors) -> [u32; 3] {
    // GD 用字色：紅和主色在有些主題分不出來
    [c.c.fg, c.z, c.c.accent]
}

impl Adam {
    pub(super) fn new() -> Adam {
        Adam {
            lr: 0.08,
            b1: 0.9,
            b2: 0.999,
            scale: 0,
            fix: true,
        }
    }

    fn draw_paths(&self, w: f64, scale: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let mut inner = Vec::new();
        let p = Plane::new(w, plot_h(w), REACH);
        SURFACE.draw(&p, None, c, &mut inner);
        // 放大 1000 倍時 GD 和動量走同一條：動量畫粗墊在下面，GD 蓋上去兩條都看得到
        let same = walk(0, self, scale).0 == walk(1, self, scale).0;
        for method in [1, 0, 2] {
            let color = colors(c)[method];
            let (wide, dot) = if same && method == 1 {
                (6.0, 7.0)
            } else {
                (2.0, 4.0)
            };
            let (path, _) = walk(method, self, scale);
            let pts: Vec<(f64, f64)> = path.iter().map(|&q| p.at(q)).collect();
            for pair in pts.windows(2) {
                segment(&mut inner, pair[0], pair[1], color, wide, false);
            }
            let &(x, y) = pts.last().unwrap_or(&(0.0, 0.0));
            dot_at(&mut inner, x, y, dot, color);
        }
        let (x, y) = p.at(START);
        dot_at(&mut inner, x, y, 5.0, c.c.fg);
        text(
            &mut inner,
            "起點",
            x + 8.0,
            y - 10.0,
            c.c.fg,
            TextAlign::Left,
        );
        // 圖例在上面一行，圖整個往下挪
        for (i, color) in colors(c).into_iter().enumerate() {
            let x = SIDE + 76.0 * i as f64;
            fill(out, x, 8.0, 16.0, 4.0, color);
            text(out, NAMES[i], x + 22.0, 10.0, c.c.fg, TextAlign::Left);
        }
        out.extend(inner.into_iter().map(|p| lower(p, LEGEND)));
    }

    fn draw_steps(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        text(
            out,
            "前 10 步各走多遠（梯度固定、學習率 0.001）",
            SIDE,
            10.0,
            c.c.fg,
            TextAlign::Left,
        );
        let all = |fix| (1..=FIRST).map(move |t| length(t, self.b1, self.b2, fix));
        let top = all(false).chain(all(true)).fold(FIX_LR, f64::max);
        let slot = (w - 2.0 * SIDE) / FIRST as f64;
        let wide = (slot * 0.65).min(36.0);
        segment(
            out,
            (SIDE, BARS_BASE),
            (w - SIDE, BARS_BASE),
            c.c.line,
            1.0,
            false,
        );
        for t in 1..=FIRST {
            let x = SIDE + slot * (t as f64 - 0.5);
            let h = |fix| length(t, self.b1, self.b2, fix) / top * BARS_H;
            let (on, other) = (h(self.fix), h(!self.fix));
            let tone = mix(c.c.bg, c.c.accent, 0.6);
            fill(out, x - wide / 2.0, BARS_BASE - on, wide, on, tone);
            frame(
                out,
                x - wide / 2.0,
                BARS_BASE - other,
                wide,
                other,
                c.c.muted,
            );
            text(
                out,
                t.to_string(),
                x,
                BARS_BASE + 13.0,
                c.c.muted,
                TextAlign::Center,
            );
        }
        let other = if self.fix { "沒修正" } else { "有修正" };
        let note = format!("實心＝選的　框＝{other}");
        text(
            out,
            note,
            SIDE,
            BARS_BASE + 34.0,
            c.c.muted,
            TextAlign::Left,
        );
    }
}

/// 整個圖元往下 `dy`
fn lower(p: Prim, dy: f64) -> Prim {
    let op = |o: PathOp| match o {
        PathOp::MoveTo(x, y) => PathOp::MoveTo(x, y + dy),
        PathOp::LineTo(x, y) => PathOp::LineTo(x, y + dy),
        PathOp::Arc(x, y, r, a, b, ccw) => PathOp::Arc(x, y + dy, r, a, b, ccw),
        PathOp::RoundRect(x, y, w, h, r) => PathOp::RoundRect(x, y + dy, w, h, r),
        other => other,
    };
    match p {
        Prim::Text {
            text,
            x,
            y,
            font,
            color,
            align,
            baseline,
        } => Prim::Text {
            text,
            x,
            y: y + dy,
            font,
            color,
            align,
            baseline,
        },
        Prim::Fill { path, color } => Prim::Fill {
            path: path.into_iter().map(op).collect(),
            color,
        },
        Prim::Stroke {
            path,
            color,
            width,
            dash,
            cap,
        } => Prim::Stroke {
            path: path.into_iter().map(op).collect(),
            color,
            width,
            dash,
            cap,
        },
        Prim::Rect { x, y, w, h, color } => Prim::Rect {
            x,
            y: y + dy,
            w,
            h,
            color,
        },
        other => other,
    }
}

impl Panel for Adam {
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
        let scale = SCALES[self.scale];
        let first_step = |method| {
            let p = walk(method, self, scale).0;
            let d = (p[1][0] - p[0][0]).hypot(p[1][1] - p[0][1]);
            num(d, 3)
        };
        let step = |t| num(length(t, self.b1, self.b2, self.fix), 5);
        vec![
            Part {
                knobs: vec![
                    slide(
                        "lr",
                        "學習率",
                        LR_LO,
                        LR_HI,
                        0.01,
                        self.lr.log10(),
                        num(self.lr, 3),
                    ),
                    slide("b1", "β₁", 0.0, 0.99, 0.01, self.b1, num(self.b1, 2)),
                    slide("b2", "β₂", 0.9, 0.999, 0.001, self.b2, num(self.b2, 3)),
                ],
                lines: (0..3).map(|m| said(m, self, 1.0)).collect(),
            },
            Part {
                knobs: vec![Knob::Pick {
                    key: "scale".into(),
                    label: "梯度放大".into(),
                    options: vec!["1 倍".into(), "1000 倍".into()],
                    at: self.scale,
                }],
                lines: vec![
                    said(0, self, scale),
                    said(2, self, scale),
                    line(
                        "GD 第一步走了（出框就算到框邊）",
                        first_step(0),
                        Tone::Plain,
                    ),
                    line("Adam 第一步走了", first_step(2), Tone::Plain),
                ],
            },
            Part {
                knobs: vec![Knob::Pick {
                    key: "fix".into(),
                    label: "偏差修正".into(),
                    options: vec!["有修正".into(), "沒修正".into()],
                    at: usize::from(!self.fix),
                }],
                lines: vec![
                    line("第 1 步走", step(1), Tone::Plain),
                    line("第 10 步走", step(FIRST), Tone::Plain),
                    line(
                        "AdamW 另外扣（θ＝2、λ＝0.1）",
                        num(FIX_LR * 0.1 * 2.0, 4),
                        Tone::Plain,
                    ),
                ],
            },
        ]
    }

    fn height(&self, part: usize, w: f64) -> f64 {
        match part {
            0 | 1 => LEGEND + plot_h(w),
            _ => BARS_BASE + 46.0,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => self.draw_paths(w, 1.0, c, &mut out),
            1 => self.draw_paths(w, SCALES[self.scale], c, &mut out),
            2 => self.draw_steps(w, c, &mut out),
            _ => {}
        }
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "lr" => {
                let lr = 10f64.powf(v.clamp(LR_LO, LR_HI));
                self.lr = (lr * 1000.0).round() / 1000.0;
            }
            "b1" => self.b1 = ((v * 100.0).round() / 100.0).clamp(0.0, 0.99),
            "b2" => self.b2 = ((v * 1000.0).round() / 1000.0).clamp(0.9, 0.999),
            "scale" => self.scale = (v.max(0.0) as usize).min(SCALES.len() - 1),
            "fix" => self.fix = v < 0.5,
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({
            "lr": self.lr, "b1": self.b1, "b2": self.b2, "scale": self.scale, "fix": self.fix,
        })
    }

    fn load(&mut self, v: &Value) {
        if let Some(lr) = v["lr"].as_f64().filter(|&x| x > 0.0) {
            self.set("lr", lr.log10());
        }
        for key in ["b1", "b2", "scale"] {
            if let Some(x) = v[key].as_f64() {
                self.set(key, x);
            }
        }
        if let Some(fix) = v["fix"].as_bool() {
            self.fix = fix;
        }
    }

    fn seen(&self) -> Vec<String> {
        let one = |l: Line| format!("{} {}", l.label, l.value);
        let paths = |scale| {
            (0..3)
                .map(|m| one(said(m, self, scale)))
                .collect::<Vec<_>>()
                .join("；")
        };
        vec![
            format!(
                "學習率 {}、β₁ {}、β₂ {}：{}",
                num(self.lr, 3),
                num(self.b1, 2),
                num(self.b2, 3),
                paths(1.0)
            ),
            format!(
                "梯度放大 {} 倍：{}",
                num(SCALES[self.scale], 0),
                paths(SCALES[self.scale])
            ),
            format!(
                "{}偏差修正：第 1 步走 {}",
                if self.fix { "有" } else { "沒有" },
                num(length(1, self.b1, self.b2, self.fix), 5)
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::clean;
    use super::*;

    fn new() -> Math {
        Math::new("adam", &Value::Null).unwrap()
    }

    #[test]
    fn lesson_numbers() {
        let mut m = new();
        assert_eq!(m.parts()[2].lines[0].value, "0.001");
        assert_eq!(m.parts()[2].lines[2].value, "0.0002");
        m.set("fix", 1.0);
        assert_eq!(m.parts()[2].lines[0].value, "0.00316");
    }

    #[test]
    fn thousand_times_gradient_throws_gd_out_but_not_adam() {
        let mut m = new();
        let adam = walk(2, &Adam::new(), 1.0).0;
        let big = walk(2, &Adam::new(), 1000.0).0;
        let far = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
        assert!(far(adam[1], big[1]) < 1e-6);
        m.set("scale", 1.0);
        assert_eq!(m.parts()[1].lines[0].value, "第 1 步衝出框外");
        assert_eq!(m.parts()[1].lines[1].tone, m.parts()[0].lines[2].tone);
    }

    #[test]
    fn extremes_stay_readable_and_state_returns() {
        let mut m = new();
        for (key, v) in [
            ("lr", 0.0),
            ("b1", 0.99),
            ("b2", 0.9),
            ("scale", 1.0),
            ("fix", 1.0),
        ] {
            m.set(key, v);
        }
        clean(&m, 3);
        let mut n = new();
        n.load(&m.save());
        assert_eq!(n.save(), m.save());
    }
}
