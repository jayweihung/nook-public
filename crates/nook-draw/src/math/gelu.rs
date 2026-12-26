//! 第一次一定對不上（weights-2）：GELU 的兩種寫法疊著畫、差值放大；
//! 對、GELU 用錯、忘了轉置三種的 logits 最大差，數字從 `params.diff` 來，沒量到就寫還沒量。
use super::deriv::Axes;
use super::*;

const X: f64 = 4.0;
const TOP_H: f64 = 190.0;
const DIFF_H: f64 = 120.0;
const BAR: f64 = 46.0;
const CASES: [&str; 3] = ["照原樣", "GELU 用 erf 版", "忘了轉置"];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Gelu {
    x: f64,
    case: usize,
    diff: Option<[f64; 3]>,
    grab: bool,
}

/// 級數展開；這裡的引數在 ±3 以內，40 項就到 f64 的精度
fn erf(x: f64) -> f64 {
    let (mut term, mut sum) = (x, x);
    for n in 1..40 {
        term *= -x * x / f64::from(n);
        sum += term / f64::from(2 * n + 1);
    }
    sum * std::f64::consts::FRAC_2_SQRT_PI
}

/// 精確版：x·Φ(x)
fn exact(x: f64) -> f64 {
    0.5 * x * (1.0 + erf(x / std::f64::consts::SQRT_2))
}

/// GPT-2 用的 tanh 近似版
fn approx(x: f64) -> f64 {
    let k = (2.0 / std::f64::consts::PI).sqrt();
    0.5 * x * (1.0 + (k * (x + 0.044715 * x * x * x)).tanh())
}

fn gap(x: f64) -> f64 {
    exact(x) - approx(x)
}

fn samples(f: fn(f64) -> f64) -> Vec<(f64, f64)> {
    (0..=240)
        .map(|i| {
            let x = -X + 2.0 * X * f64::from(i) / 240.0;
            (x, f(x))
        })
        .collect()
}

/// 差值圖縱軸的上下限：略大於整段裡最大的差
fn reach() -> f64 {
    samples(gap).iter().fold(0.0f64, |m, p| m.max(p.1.abs())) * 1.25
}

fn top_axes(w: f64) -> Axes {
    Axes::new(w, TOP_H, (-X, X), (-0.6, X + 0.2))
}

fn diff_axes(w: f64) -> Axes {
    let r = reach();
    Axes::new(w, DIFF_H, (-X, X), (-r, r))
}

/// 下圖的 1 在畫面上是上圖的幾倍長
fn zoom(w: f64) -> f64 {
    let per = |a: &Axes| a.at(0.0, 0.0).1 - a.at(0.0, reach()).1;
    per(&diff_axes(w)) / per(&top_axes(w))
}

fn small(v: f64) -> String {
    if v != 0.0 && v.abs() < 1e-3 {
        format!("{v:.1e}")
    } else {
        num(v, 4)
    }
}

/// 往下搬 `dy`
fn lower(p: Prim, dy: f64) -> Prim {
    let op = |o: PathOp| match o {
        PathOp::MoveTo(x, y) => PathOp::MoveTo(x, y + dy),
        PathOp::LineTo(x, y) => PathOp::LineTo(x, y + dy),
        other => other,
    };
    match p {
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
        other => other,
    }
}

impl Gelu {
    pub(super) fn new(params: &Value) -> Gelu {
        let diff = params["diff"]
            .as_array()
            .filter(|l| l.len() == 3)
            .and_then(|l| {
                let v: Vec<f64> = l
                    .iter()
                    .filter_map(Value::as_f64)
                    .filter(|x| x.is_finite() && *x >= 0.0)
                    .collect();
                <[f64; 3]>::try_from(v).ok()
            });
        Gelu {
            x: 2.3,
            case: 1,
            diff,
            grab: false,
        }
    }

    fn draw_curves(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let a = top_axes(w);
        let (zx, zy) = a.at(-X, 0.0);
        segment(out, (zx, zy), (a.at(X, 0.0).0, zy), c.c.muted, 1.0, false);
        a.path(out, &samples(exact), c.c.accent, 4.0, false);
        a.path(out, &samples(approx), c.z, 1.5, false);
        let (x, up) = a.at(self.x, exact(self.x));
        segment(out, (x, 8.0), (x, TOP_H - 8.0), c.x, 1.0, true);
        dot_at(out, x, up, 6.0, c.x);
        text(out, "粗線 erf 版", 0.0, 10.0, c.c.accent, TextAlign::Left);
        text(out, "細線 tanh 版", 0.0, 28.0, c.z, TextAlign::Left);
        text(out, "兩條看起來一樣", 0.0, 46.0, c.c.muted, TextAlign::Left);

        let d = diff_axes(w);
        let top = TOP_H + 20.0;
        let said = format!("差值（erf − tanh），放大 {} 倍", num(zoom(w), 0));
        text(out, said, 0.0, TOP_H + 10.0, c.c.fg, TextAlign::Left);
        let mut inner = Vec::new();
        let (l, mid) = d.at(-X, 0.0);
        segment(
            &mut inner,
            (l, mid),
            (d.at(X, 0.0).0, mid),
            c.c.muted,
            1.0,
            false,
        );
        d.path(&mut inner, &samples(gap), c.x, 2.0, false);
        out.extend(inner.into_iter().map(|p| lower(p, top)));
        let (x, y) = d.at(self.x, gap(self.x));
        dot_at(out, x, y + top, 6.0, c.x);
    }

    fn draw_cases(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let Some(diff) = self.diff else {
            text(
                out,
                "三種的 logits 差還沒量",
                0.0,
                12.0,
                c.c.muted,
                TextAlign::Left,
            );
            return;
        };
        // 差好幾個數量級：長度照對數，1e-7 是起點
        let size = |v: f64| (v.max(1e-7).log10() + 7.0).max(0.0);
        let top = diff.iter().fold(1.0f64, |m, &v| m.max(size(v)));
        for (i, (label, v)) in CASES.iter().zip(diff).enumerate() {
            let y = i as f64 * BAR;
            let tone = if i == self.case {
                c.c.accent
            } else {
                c.c.muted
            };
            text(out, *label, 0.0, y + 9.0, c.c.fg, TextAlign::Left);
            text(out, small(v), w, y + 9.0, c.c.fg, TextAlign::Right);
            fill(out, 0.0, y + 20.0, (w * size(v) / top).max(3.0), 18.0, tone);
        }
        let note = "條長照對數，不是照倍數";
        text(out, note, 0.0, 3.0 * BAR + 10.0, c.c.muted, TextAlign::Left);
    }
}

impl Panel for Gelu {
    fn parts(&self) -> Vec<Part> {
        let measured = match self.diff {
            Some(d) => line("logits 最大差", small(d[self.case]), Tone::Good),
            None => line("logits 最大差", "還沒量", Tone::Plain),
        };
        vec![
            Part {
                knobs: vec![Knob::Slide {
                    key: "x".into(),
                    label: "x".into(),
                    lo: -X,
                    hi: X,
                    step: 0.1,
                    v: self.x,
                    text: num(self.x, 1),
                }],
                lines: vec![
                    line("erf 版", num(exact(self.x), 6), Tone::Plain),
                    line("tanh 版", num(approx(self.x), 6), Tone::Plain),
                    line("差", small(gap(self.x)), Tone::Good),
                ],
            },
            Part {
                knobs: vec![Knob::Pick {
                    key: "case".into(),
                    label: "哪一種".into(),
                    options: CASES.iter().map(|s| s.to_string()).collect(),
                    at: self.case,
                }],
                lines: vec![line("情況", CASES[self.case], Tone::Plain), measured],
            },
        ]
    }

    fn height(&self, part: usize, _w: f64) -> f64 {
        match part {
            0 => TOP_H + 20.0 + DIFF_H,
            _ if self.diff.is_some() => 3.0 * BAR + 22.0,
            _ => 24.0,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => self.draw_curves(w, c, &mut out),
            1 => self.draw_cases(w, c, &mut out),
            _ => {}
        }
        out
    }

    fn down(&mut self, part: usize, w: f64, x: f64, y: f64) -> bool {
        // 兩個紅點抓得到；圖上別的地方要能捲頁面，點一下跳過去走 tap
        self.grab = part == 0 && {
            let (px, py) = diff_axes(w).at(self.x, gap(self.x));
            let dots = [
                top_axes(w).at(self.x, exact(self.x)),
                (px, py + TOP_H + 20.0),
            ];
            near(&dots, x, y).is_some()
        };
        self.grab
    }

    fn tap(&mut self, part: usize, w: f64, x: f64, y: f64) {
        match part {
            0 => self.set("x", top_axes(w).back(x)),
            1 if y >= 0.0 && self.diff.is_some() => {
                let i = (y / BAR) as usize;
                if i < CASES.len() {
                    self.case = i;
                }
            }
            _ => {}
        }
    }

    fn drag(&mut self, _part: usize, w: f64, x: f64, _y: f64) {
        if self.grab {
            self.set("x", top_axes(w).back(x));
        }
    }

    fn up(&mut self) {
        self.grab = false;
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "x" => self.x = ((v * 10.0).round() / 10.0).clamp(-X, X),
            "case" => self.case = (v.round().max(0.0) as usize).min(CASES.len() - 1),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"x": self.x, "case": self.case})
    }

    fn load(&mut self, v: &Value) {
        for key in ["x", "case"] {
            if let Some(n) = v[key].as_f64() {
                self.set(key, n);
            }
        }
    }

    fn seen(&self) -> Vec<String> {
        vec![
            format!(
                "x＝{}：erf 版 {}、tanh 版 {}，差 {}",
                num(self.x, 1),
                num(exact(self.x), 6),
                num(approx(self.x), 6),
                small(gap(self.x))
            ),
            match self.diff {
                Some(d) => format!(
                    "看的是「{}」：logits 最大差 {}",
                    CASES[self.case],
                    small(d[self.case])
                ),
                None => "三種的 logits 差還沒量".to_string(),
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::clean;
    use super::*;

    #[test]
    fn two_gelus_differ_a_little() {
        assert!((erf(1.0) - 0.842_700_792_949_715).abs() < 1e-12);
        assert!((exact(1.0) - 0.841_344_746_068_543).abs() < 1e-12);
        let worst = samples(gap).iter().fold(0.0f64, |m, p| m.max(p.1.abs()));
        assert!(worst > 1e-4 && worst < 1e-3, "{worst}");
    }

    #[test]
    fn numbers_only_when_measured() {
        let m = Math::new("gelu", &Value::Null).unwrap();
        assert_eq!(m.parts()[1].lines[1].value, "還沒量");
        clean(&m, 2);
        let mut m = Math::new("gelu", &json!({"diff": [2e-5, 0.01, 30.0]})).unwrap();
        assert_eq!(m.parts()[1].lines[1].value, "0.01");
        m.tap(1, 330.0, 5.0, BAR * 2.5);
        assert_eq!(m.parts()[1].lines[1].value, "30");
        clean(&m, 2);
    }

    #[test]
    fn drag_and_state_returns() {
        let mut m = Math::new("gelu", &Value::Null).unwrap();
        let (x, y) = top_axes(330.0).at(2.3, exact(2.3));
        assert!(m.down(0, 330.0, x, y));
        m.drag(0, 330.0, 9999.0, 0.0);
        m.up();
        assert_eq!(m.save()["x"], json!(4.0));
        let mut n = Math::new("gelu", &Value::Null).unwrap();
        n.load(&m.save());
        assert_eq!(n.save(), m.save());
    }
}
