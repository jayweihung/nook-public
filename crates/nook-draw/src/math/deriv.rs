//! 微分（math-05）：拖曲線上的點看切線、h 越小誤差怎麼走、sigmoid 兩端的梯度消失。
use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Curve {
    Square,
    Sigmoid,
    Tanh,
    Relu,
    Gelu,
}

const CURVES: [(Curve, &str); 5] = [
    (Curve::Square, "x²"),
    (Curve::Sigmoid, "sigmoid"),
    (Curve::Tanh, "tanh"),
    (Curve::Relu, "ReLU"),
    (Curve::Gelu, "GELU"),
];
/// h 的指數範圍
const H_LO: f64 = -12.0;
const H_HI: f64 = -1.0;
/// 誤差圖的 y（log10）；誤差 0 畫在最底
const E_LO: f64 = -17.0;
const E_HI: f64 = 1.0;
const FLAT_REACH: f64 = 10.0;
/// 斜率小於這個就標梯度消失
const VANISH: f64 = 0.01;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Deriv {
    curve: usize,
    x: f64,
    /// h＝10 的幾次方
    h: f64,
    /// 第三段 sigmoid 上的點
    flat_x: f64,
    grab: bool,
}

fn sigmoid(x: f64) -> f64 {
    1.0 / (1.0 + (-x).exp())
}

/// GPT-2 用的 GELU 近似（gelu_new）裡的 tanh，和括號裡那串的導數
fn gelu_tanh(x: f64) -> (f64, f64) {
    let k = (2.0 / std::f64::consts::PI).sqrt();
    let u = k * (x + 0.044715 * x * x * x);
    (u.tanh(), k * (1.0 + 3.0 * 0.044715 * x * x))
}

impl Curve {
    fn f(self, x: f64) -> f64 {
        match self {
            Curve::Square => x * x,
            Curve::Sigmoid => sigmoid(x),
            Curve::Tanh => x.tanh(),
            Curve::Relu => x.max(0.0),
            Curve::Gelu => 0.5 * x * (1.0 + gelu_tanh(x).0),
        }
    }

    /// 真的斜率；尖角 → None
    fn slope(self, x: f64) -> Option<f64> {
        Some(match self {
            Curve::Square => 2.0 * x,
            Curve::Sigmoid => sigmoid(x) * (1.0 - sigmoid(x)),
            Curve::Tanh => 1.0 - x.tanh().powi(2),
            Curve::Relu if x == 0.0 => return None,
            Curve::Relu => f64::from(u8::from(x > 0.0)),
            // 要用解析式：拿中央差當「真的」，h＝1e-5 的誤差會變成 0
            Curve::Gelu => {
                let (t, du) = gelu_tanh(x);
                0.5 * (1.0 + t) + 0.5 * x * (1.0 - t * t) * du
            }
        })
    }

    fn reach(self) -> f64 {
        match self {
            Curve::Square => 4.0,
            _ => 8.0,
        }
    }
}

/// 函數圖：資料範圍對到 (left, top, width, height)
pub(super) struct Axes {
    pub(super) x: (f64, f64),
    pub(super) y: (f64, f64),
    /// y 軸標哪個數
    pub(super) mark: f64,
    pub(super) left: f64,
    pub(super) top: f64,
    pub(super) w: f64,
    pub(super) h: f64,
}

impl Axes {
    pub(super) fn new(w: f64, h: f64, x: (f64, f64), y: (f64, f64)) -> Axes {
        Axes {
            x,
            y,
            mark: y.1,
            left: 40.0,
            top: 12.0,
            w: (w - 52.0).max(1.0),
            h: (h - 34.0).max(1.0),
        }
    }

    fn of(curve: Curve, w: f64, h: f64, reach: f64) -> Axes {
        let (mut lo, mut hi) = (0.0f64, 0.0f64);
        for i in 0..=80 {
            let v = curve.f(-reach + reach * f64::from(i) / 40.0);
            lo = lo.min(v);
            hi = hi.max(v);
        }
        let pad = (hi - lo) * 0.08;
        let mut a = Axes::new(w, h, (-reach, reach), (lo - pad, hi + pad));
        a.mark = hi.round().max(1.0);
        a
    }

    pub(super) fn at(&self, x: f64, y: f64) -> (f64, f64) {
        (
            self.left + (x - self.x.0) / (self.x.1 - self.x.0) * self.w,
            self.top + (self.y.1 - y) / (self.y.1 - self.y.0) * self.h,
        )
    }

    /// 像素 x → 資料 x
    pub(super) fn back(&self, px: f64) -> f64 {
        self.x.0 + (px - self.left) / self.w * (self.x.1 - self.x.0)
    }

    fn inside(&self, p: (f64, f64)) -> bool {
        (self.left - 0.5..=self.left + self.w + 0.5).contains(&p.0)
            && (self.top - 0.5..=self.top + self.h + 0.5).contains(&p.1)
    }

    /// 折線；超出圖框的段不畫
    pub(super) fn path(
        &self,
        out: &mut Vec<Prim>,
        pts: &[(f64, f64)],
        color: u32,
        width: f64,
        dash: bool,
    ) {
        let mut path = Vec::new();
        let mut pen = false;
        for &(x, y) in pts {
            let p = self.at(x, y);
            if !self.inside(p) {
                pen = false;
                continue;
            }
            path.push(if pen {
                PathOp::LineTo(p.0, p.1)
            } else {
                PathOp::MoveTo(p.0, p.1)
            });
            pen = true;
        }
        out.push(Prim::Stroke {
            path,
            color: css(color),
            width,
            dash: if dash { vec![5.0, 4.0] } else { Vec::new() },
            cap: LineCap::Round,
        });
    }

    fn curve(&self, out: &mut Vec<Prim>, curve: Curve, c: &WaveColors) {
        let zero = self.at(0.0, 0.0);
        segment(
            out,
            (self.left, zero.1),
            (self.left + self.w, zero.1),
            c.c.muted,
            1.0,
            false,
        );
        segment(
            out,
            (zero.0, self.top),
            (zero.0, self.top + self.h),
            c.c.muted,
            1.0,
            false,
        );
        let below = self.top + self.h + 12.0;
        for x in [self.x.0, 0.0, self.x.1] {
            text(
                out,
                num(x, 0),
                self.at(x, 0.0).0,
                below,
                c.c.muted,
                TextAlign::Center,
            );
        }
        let y = self.at(0.0, self.mark).1;
        let mark = num(self.mark, 0);
        text(out, mark, self.left - 6.0, y, c.c.muted, TextAlign::Right);
        let n = 160;
        let pts: Vec<(f64, f64)> = (0..=n)
            .map(|i| {
                let x = self.x.0 + (self.x.1 - self.x.0) * f64::from(i) / f64::from(n);
                (x, curve.f(x))
            })
            .collect();
        self.path(out, &pts, c.c.accent, 2.5, false);
    }

    /// 點和切線（尖角不畫切線）
    fn point(&self, out: &mut Vec<Prim>, curve: Curve, x: f64, c: &WaveColors) {
        let y = curve.f(x);
        if let Some(s) = curve.slope(x) {
            let span = (self.x.1 - self.x.0) / 5.0;
            let pts: Vec<(f64, f64)> = (-20..=20)
                .map(|i| {
                    let dx = span * f64::from(i) / 20.0;
                    (x + dx, y + s * dx)
                })
                .collect();
            self.path(out, &pts, c.z, 2.0, false);
        }
        let p = self.at(x, y);
        dot_at(out, p.0, p.1, 6.0, c.c.fg);
    }
}

/// 10 的幾次方，指數寫成上標（10⁻⁵）
fn power_of_ten(e: f64) -> String {
    let sup: String = num(e, 0)
        .chars()
        .map(|c| match c {
            '-' => '⁻',
            '0'..='9' => {
                ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'][c as usize - '0' as usize]
            }
            c => c,
        })
        .collect();
    format!("10{sup}")
}

/// 很小的數用科學記號
fn small(v: f64) -> String {
    if v != 0.0 && v.abs() < 1e-3 {
        format!("{v:.1e}")
    } else {
        num(v, 6)
    }
}

impl Deriv {
    pub(super) fn new() -> Deriv {
        // 課裡的例子：x² 在 3、h＝0.1
        Deriv {
            curve: 0,
            x: 3.0,
            h: -1.0,
            flat_x: 0.0,
            grab: false,
        }
    }

    fn kind(&self) -> Curve {
        CURVES[self.curve].0
    }

    fn plot_h(w: f64) -> f64 {
        (w * 0.75).min(300.0)
    }

    /// (前差, 中央差)
    fn estimate(&self, h: f64) -> (f64, f64) {
        let f = |x| self.kind().f(x);
        let x = self.x;
        ((f(x + h) - f(x)) / h, (f(x + h) - f(x - h)) / (2.0 * h))
    }

    fn slope_line(curve: Curve, x: f64) -> Line {
        match curve.slope(x) {
            Some(s) => line("斜率", small(s), Tone::Plain),
            None => line("斜率", "不可微（尖角）", Tone::Bad),
        }
    }

    fn flat_lines(&self) -> Vec<Line> {
        let s = Curve::Sigmoid.slope(self.flat_x).unwrap_or(0.0);
        let mut lines = vec![
            line("sigmoid(x)", num(sigmoid(self.flat_x), 6), Tone::Plain),
            line("斜率", small(s), Tone::Plain),
        ];
        lines.push(if s < VANISH {
            line(
                "梯度消失",
                format!("斜率只剩 x=0 時（0.25）的 1/{}", num(0.25 / s, 0)),
                Tone::Bad,
            )
        } else {
            line("梯度", "還推得動", Tone::Good)
        });
        lines
    }

    fn draw_errors(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let h = Self::plot_h(w);
        let a = Axes::new(w, h, (H_LO, H_HI), (E_LO, E_HI));
        for e in [0.0, -4.0, -8.0, -12.0, -16.0] {
            let y = a.at(H_LO, e).1;
            segment(out, (a.left, y), (a.left + a.w, y), c.c.line, 1.0, false);
            text(
                out,
                format!("1e{}", num(e, 0)),
                a.left - 4.0,
                y,
                c.c.muted,
                TextAlign::Right,
            );
        }
        for e in [-12.0, -9.0, -6.0, -3.0, -1.0] {
            let x = a.at(e, E_LO).0;
            // 最右邊那個靠右寫，才不會超出畫面
            let align = if e == H_HI {
                TextAlign::Right
            } else {
                TextAlign::Center
            };
            let label = format!("1e{}", num(e, 0));
            text(out, label, x, a.top + a.h + 12.0, c.c.muted, align);
        }
        text(
            out,
            "直：誤差　橫：h",
            w / 2.0,
            a.top,
            c.c.muted,
            TextAlign::Center,
        );
        let Some(truth) = self.kind().slope(self.x) else {
            text(
                out,
                "尖角：沒有斜率可以比",
                w / 2.0,
                h / 2.0,
                c.x,
                TextAlign::Center,
            );
            return;
        };
        let now = a.at(self.h, E_LO).0;
        // 上緣留給「直：誤差　橫：h」，虛線不穿過字
        segment(
            out,
            (now, a.top + 8.0),
            (now, a.top + a.h),
            c.c.fg,
            1.0,
            true,
        );
        let log = |err: f64| {
            if err > 0.0 {
                err.log10().clamp(E_LO, E_HI)
            } else {
                E_LO
            }
        };
        let (mut fwd, mut ctr) = (Vec::new(), Vec::new());
        for i in 0..=44 {
            let e = H_LO + f64::from(i) * 0.25;
            let (f, m) = self.estimate(10f64.powf(e));
            fwd.push((e, log((f - truth).abs())));
            ctr.push((e, log((m - truth).abs())));
        }
        a.path(out, &fwd, c.c.accent, 2.5, false);
        a.path(out, &ctr, c.z, 2.0, true);
        text(
            out,
            "— 前差",
            a.left + 6.0,
            a.top + 20.0,
            c.c.accent,
            TextAlign::Left,
        );
        text(
            out,
            "┄ 中央差",
            a.left + 6.0,
            a.top + 36.0,
            c.z,
            TextAlign::Left,
        );
    }
}

impl Panel for Deriv {
    fn parts(&self) -> Vec<Part> {
        let pick = || Knob::Pick {
            key: "curve".into(),
            label: "曲線".into(),
            options: CURVES.iter().map(|c| c.1.to_string()).collect(),
            at: self.curve,
        };
        let slide = |key: &str, lo: f64, hi: f64, v: f64| Knob::Slide {
            key: key.into(),
            label: "x".into(),
            lo,
            hi,
            step: 0.1,
            v,
            text: num(v, 1),
        };
        let reach = self.kind().reach();
        let step = 10f64.powf(self.h);
        let (fwd, ctr) = self.estimate(step);
        let mut errors = vec![
            line("前差", num(fwd, 8), Tone::Plain),
            line("中央差", num(ctr, 8), Tone::Plain),
        ];
        match self.kind().slope(self.x) {
            Some(truth) => errors.extend([
                line("真的斜率", num(truth, 8), Tone::Plain),
                line("前差誤差", small((fwd - truth).abs()), Tone::Plain),
                line("中央差誤差", small((ctr - truth).abs()), Tone::Plain),
            ]),
            None => errors.push(line("真的斜率", "不可微（尖角）", Tone::Bad)),
        }
        vec![
            Part {
                knobs: vec![pick(), slide("x", -reach, reach, self.x)],
                lines: vec![
                    line("f(x)", num(self.kind().f(self.x), 4), Tone::Plain),
                    Self::slope_line(self.kind(), self.x),
                ],
            },
            Part {
                knobs: vec![
                    pick(),
                    Knob::Slide {
                        key: "h".into(),
                        label: "h".into(),
                        lo: H_LO,
                        hi: H_HI,
                        step: 1.0,
                        v: self.h,
                        text: power_of_ten(self.h),
                    },
                ],
                lines: errors,
            },
            Part {
                knobs: vec![slide("flat", -FLAT_REACH, FLAT_REACH, self.flat_x)],
                lines: self.flat_lines(),
            },
        ]
    }

    fn height(&self, part: usize, w: f64) -> f64 {
        match part {
            0..=2 => Self::plot_h(w),
            _ => 0.0,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        let h = Self::plot_h(w);
        match part {
            0 => {
                let a = Axes::of(self.kind(), w, h, self.kind().reach());
                a.curve(&mut out, self.kind(), c);
                a.point(&mut out, self.kind(), self.x, c);
            }
            1 => self.draw_errors(w, c, &mut out),
            2 => {
                let a = Axes::of(Curve::Sigmoid, w, h, FLAT_REACH);
                a.curve(&mut out, Curve::Sigmoid, c);
                a.point(&mut out, Curve::Sigmoid, self.flat_x, c);
                if Curve::Sigmoid.slope(self.flat_x).unwrap_or(0.0) < VANISH {
                    text(
                        &mut out,
                        "梯度消失：幾乎是平的",
                        w / 2.0,
                        h / 2.0 - 20.0,
                        c.x,
                        TextAlign::Center,
                    );
                }
            }
            _ => {}
        }
        out
    }

    fn down(&mut self, part: usize, w: f64, x: f64, y: f64) -> bool {
        let h = Self::plot_h(w);
        let (curve, at, reach) = match part {
            0 => (self.kind(), self.x, self.kind().reach()),
            2 => (Curve::Sigmoid, self.flat_x, FLAT_REACH),
            _ => return false,
        };
        let p = Axes::of(curve, w, h, reach).at(at, curve.f(at));
        self.grab = (p.0 - x).hypot(p.1 - y) <= GRAB;
        self.grab
    }

    fn drag(&mut self, part: usize, w: f64, x: f64, _: f64) {
        if !self.grab || !x.is_finite() {
            return;
        }
        let h = Self::plot_h(w);
        match part {
            0 => {
                let v = Axes::of(self.kind(), w, h, self.kind().reach()).back(x);
                self.set("x", v);
            }
            2 => {
                let v = Axes::of(Curve::Sigmoid, w, h, FLAT_REACH).back(x);
                self.set("flat", v);
            }
            _ => {}
        }
    }

    fn up(&mut self) {
        self.grab = false;
    }

    fn set(&mut self, key: &str, v: f64) {
        // 吸到 0.1（拉得到剛好 0，ReLU 的尖角）
        let tenth = |reach: f64| (v * 10.0).round().clamp(-reach * 10.0, reach * 10.0) / 10.0 + 0.0;
        match key {
            "curve" => {
                self.curve = (v.max(0.0) as usize).min(CURVES.len() - 1);
                let reach = self.kind().reach();
                self.x = self.x.clamp(-reach, reach);
            }
            "x" => self.x = tenth(self.kind().reach()),
            "h" => self.h = v.round().clamp(H_LO, H_HI),
            "flat" => self.flat_x = tenth(FLAT_REACH),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"curve": self.curve, "x": self.x, "h": self.h, "flat": self.flat_x})
    }

    fn load(&mut self, v: &Value) {
        for key in ["curve", "x", "h", "flat"] {
            if let Some(x) = v[key].as_f64() {
                self.set(key, x);
            }
        }
    }

    fn seen(&self) -> Vec<String> {
        let (fwd, ctr) = self.estimate(10f64.powf(self.h));
        let flat: Vec<String> = self
            .flat_lines()
            .iter()
            .map(|l| format!("{} {}", l.label, l.value))
            .collect();
        vec![
            format!(
                "{} 在 x={}：斜率 {}",
                CURVES[self.curve].1,
                num(self.x, 1),
                Self::slope_line(self.kind(), self.x).value
            ),
            format!(
                "h={}：前差 {}、中央差 {}",
                power_of_ten(self.h),
                num(fwd, 8),
                num(ctr, 8)
            ),
            format!("sigmoid 在 x={}：{}", num(self.flat_x, 1), flat.join("、")),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    fn new() -> Math {
        Math::new("deriv", &Value::Null).unwrap()
    }

    fn values(m: &Math, part: usize) -> Vec<String> {
        m.parts()[part]
            .lines
            .iter()
            .map(|l| l.value.clone())
            .collect()
    }

    #[test]
    fn quiz_numbers() {
        let mut m = new();
        assert_eq!(values(&m, 0), ["9", "6"]);
        assert_eq!(values(&m, 1)[..3], ["6.1", "6", "6"]);
        m.set("curve", 1.0);
        m.set("x", 0.0);
        assert_eq!(values(&m, 0)[1], "0.25");
        m.set("flat", 8.0);
        assert_eq!(values(&m, 2)[1], "3.4e-4");
        assert_eq!(m.parts()[2].lines[2].tone, Tone::Bad);
    }

    #[test]
    fn h_is_written_as_a_power() {
        let mut m = new();
        m.set("h", -12.0);
        let Knob::Slide { text, .. } = &m.parts()[1].knobs[1] else {
            panic!("不是滑桿");
        };
        assert_eq!(text, "10⁻¹²");
        assert!(m.seen()[1].starts_with("h=10⁻¹²："));
    }

    #[test]
    fn relu_corner_by_dragging() {
        let mut m = new();
        m.set("curve", 3.0);
        m.set("x", -2.0);
        assert_eq!(values(&m, 0)[1], "0");
        let w = 330.0;
        let a = Axes::of(Curve::Relu, w, Deriv::plot_h(w), 8.0);
        let (x, y) = a.at(-2.0, 0.0);
        assert!(m.down(0, w, x, y - 15.0));
        m.drag(0, w, a.at(0.01, 0.0).0, 0.0);
        m.up();
        assert_eq!(values(&m, 0)[1], "不可微（尖角）");
        assert_eq!(values(&m, 1).last().unwrap(), "不可微（尖角）");
    }

    #[test]
    fn gelu_truth_is_analytic() {
        // 課裡的表：GPT-2 gelu_new 在 x=1 的斜率 1.0830
        assert_eq!(num(Curve::Gelu.slope(1.0).unwrap(), 4), "1.083");
        let mut m = new();
        m.set("curve", 4.0);
        m.set("x", 1.0);
        m.set("h", -5.0);
        assert_ne!(values(&m, 1)[4], "0");
    }

    #[test]
    fn every_curve_and_h_draws() {
        let mut m = new();
        for curve in 0..5 {
            for (x, h) in [(-8.0, -12.0), (0.0, -6.0), (8.0, -1.0)] {
                m.set("curve", f64::from(curve));
                m.set("x", x);
                m.set("h", h);
                m.set("flat", x);
                m.seen();
                for w in [330.0, 800.0] {
                    for part in 0..3 {
                        let p = m.prims(part, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                        let all = format!("{p:?}");
                        assert!(
                            !all.contains("NaN") && !all.contains("inf"),
                            "{curve} {x} {h}"
                        );
                    }
                }
            }
        }
        let mut n = new();
        n.load(&m.save());
        assert_eq!(n.save(), m.save());
    }
}
