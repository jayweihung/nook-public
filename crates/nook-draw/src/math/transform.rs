//! 矩陣就是變形（math-03）：拉四格看格線怎麼走、旋轉／縮放／投影、6 個字過 Q、K、V 三個鏡頭。
use super::*;

/// [[左上, 右上], [左下, 右下]]，乘直行向量
type Mat = [[f64; 2]; 2];

const IDENTITY: Mat = [[1.0, 0.0], [0.0, 1.0]];
/// 不對稱的 F，翻面看得出來
const SHAPE: [[f64; 2]; 10] = [
    [0.0, 0.0],
    [0.0, 2.0],
    [1.4, 2.0],
    [1.4, 1.6],
    [0.4, 1.6],
    [0.4, 1.2],
    [1.0, 1.2],
    [1.0, 0.8],
    [0.4, 0.8],
    [0.4, 0.0],
];
/// 拿來看長度有沒有變的向量
const PROBE: [f64; 2] = [1.0, 1.0];
/// 格線畫到原座標的 ±GRID
const GRID: i32 = 6;
const LENS_TITLE: f64 = 20.0;
/// 窄於這個寬度，三個鏡頭排兩列
const NARROW: f64 = 480.0;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Transform {
    free: Mat,
    /// 第二段：0 旋轉、1 縮放、2 投影
    kind: usize,
    angle: f64,
    scale: [f64; 2],
    line_at: f64,
    words: Vec<(String, [f64; 2])>,
    /// Q、K、V
    lens: [Mat; 3],
    /// 第三段：誰看誰
    who: [usize; 2],
}

fn apply(m: Mat, p: [f64; 2]) -> [f64; 2] {
    [
        m[0][0] * p[0] + m[0][1] * p[1],
        m[1][0] * p[0] + m[1][1] * p[1],
    ]
}

/// 四捨五入掉浮點誤差，投影的行列式才會是 0
fn det(m: Mat) -> f64 {
    ((m[0][0] * m[1][1] - m[0][1] * m[1][0]) * 1e6).round() / 1e6
}

fn matrix(v: &Value) -> Option<Mat> {
    let n = |i: usize, j: usize| v[i][j].as_f64().filter(|x| x.abs() <= 100.0);
    Some([[n(0, 0)?, n(0, 1)?], [n(1, 0)?, n(1, 1)?]])
}

fn show(m: Mat) -> String {
    let n = |v: f64| num(v, 2);
    format!(
        "[[{}, {}], [{}, {}]]",
        n(m[0][0]),
        n(m[0][1]),
        n(m[1][0]),
        n(m[1][1])
    )
}

fn area(m: Mat) -> Line {
    let d = det(m);
    if d == 0.0 {
        line("面積倍數", "0（壓扁了）", Tone::Bad)
    } else if d < 0.0 {
        line("面積倍數", format!("{}（翻面）", num(-d, 2)), Tone::Bad)
    } else {
        line("面積倍數", num(d, 2), Tone::Plain)
    }
}

/// 線段裁在 ±ext 的正方形裡；整段在外面 → None
fn inside(a: [f64; 2], b: [f64; 2], ext: f64) -> Option<([f64; 2], [f64; 2])> {
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    for i in 0..2 {
        let d = b[i] - a[i];
        if d.abs() < 1e-12 {
            if a[i].abs() > ext {
                return None;
            }
            continue;
        }
        let (t0, t1) = ((-ext - a[i]) / d, (ext - a[i]) / d);
        lo = lo.max(t0.min(t1));
        hi = hi.min(t0.max(t1));
    }
    let at = |t: f64| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
    (lo <= hi).then(|| (at(lo), at(hi)))
}

impl Transform {
    pub(super) fn new(params: &Value) -> Option<Transform> {
        let words = params["words"]
            .as_array()?
            .iter()
            .map(|w| match w["v"].as_array()?.as_slice() {
                [x, y] => {
                    let at = |v: &Value| v.as_f64().filter(|x| x.abs() <= 100.0);
                    Some((w["w"].as_str()?.to_string(), [at(x)?, at(y)?]))
                }
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        if !(2..=12).contains(&words.len()) {
            return None;
        }
        Some(Transform {
            free: IDENTITY,
            kind: 0,
            angle: 45.0,
            scale: [2.0, 3.0],
            line_at: 0.0,
            words,
            lens: [
                matrix(&params["q"])?,
                matrix(&params["k"])?,
                matrix(&params["v"])?,
            ],
            who: [0, 1],
        })
    }

    fn preset(&self) -> Mat {
        match self.kind {
            0 => {
                let (s, c) = self.angle.to_radians().sin_cos();
                [[c, -s], [s, c]]
            }
            1 => [[self.scale[0], 0.0], [0.0, self.scale[1]]],
            _ => {
                let (s, c) = self.line_at.to_radians().sin_cos();
                [[c * c, c * s], [c * s, s * s]]
            }
        }
    }

    fn score(&self, from: usize, to: usize) -> f64 {
        let q = apply(self.lens[0], self.words[from].1);
        let k = apply(self.lens[1], self.words[to].1);
        q[0] * k[0] + q[1] * k[1]
    }

    fn looks(&self, from: usize, to: usize) -> Line {
        line(
            &format!("{} 看 {}", self.words[from].0, self.words[to].0),
            num(self.score(from, to), 2),
            Tone::Plain,
        )
    }

    fn side(w: f64) -> f64 {
        w.min(360.0)
    }

    /// 格線和圖案經過 `m` 之後的樣子
    fn warp(&self, w: f64, mat: Mat, ghost: bool, c: &WaveColors, out: &mut Vec<Prim>) {
        let pts: Vec<[f64; 2]> = SHAPE.iter().map(|&p| apply(mat, p)).collect();
        let ext = pts.iter().chain(SHAPE.iter()).fold(4.0f64, |m, p| {
            m.max(p[0].abs().ceil()).max(p[1].abs().ceil())
        });
        let p = Plane::new(w, Self::side(w), ext);
        p.grid(out, c);
        let warped = mix(c.c.bg, c.c.accent, 0.45);
        for i in -GRID..=GRID {
            let v = f64::from(i);
            let far = f64::from(GRID);
            for (a, b) in [([v, -far], [v, far]), ([-far, v], [far, v])] {
                if let Some((a, b)) = inside(apply(mat, a), apply(mat, b), ext) {
                    segment(out, p.at(a), p.at(b), warped, 1.0, false);
                }
            }
        }
        let path = |pts: &[[f64; 2]]| {
            let mut path: Vec<PathOp> = pts
                .iter()
                .enumerate()
                .map(|(i, &v)| {
                    let (x, y) = p.at(v);
                    if i == 0 {
                        PathOp::MoveTo(x, y)
                    } else {
                        PathOp::LineTo(x, y)
                    }
                })
                .collect();
            path.push(PathOp::Close);
            path
        };
        if ghost {
            out.push(Prim::Stroke {
                path: path(&SHAPE),
                color: css(c.c.muted),
                width: 1.5,
                dash: vec![4.0, 3.0],
                cap: LineCap::Butt,
            });
        }
        out.push(Prim::Fill {
            path: path(&pts),
            color: css(mix(c.c.bg, c.z, 0.6)),
        });
        // 壓成一條線時填色看不到，外框一定要畫
        out.push(Prim::Stroke {
            path: path(&pts),
            color: css(c.z),
            width: 2.0,
            dash: Vec::new(),
            cap: LineCap::Round,
        });
        let origin = p.at([0.0, 0.0]);
        let mut taken = Vec::new();
        let middle = pts.iter().map(|p| p[0]).sum::<f64>() / pts.len() as f64;
        for (basis, name, color) in [
            ([1.0, 0.0], "(1,0)", c.c.accent),
            ([0.0, 1.0], "(0,1)", c.x),
        ] {
            let tip = p.at(apply(mat, basis));
            arrow(out, origin, tip, color, 3.0, false);
            // 不只靠顏色分：尖端寫它原本是哪一支
            // 字放在圖案的另一側，白底才不會蓋住圖案
            let left = apply(mat, basis)[0] < middle;
            let x = if left { tip.0 - 40.0 } else { tip.0 + 6.0 };
            let x = x.min(w - 36.0).max(2.0);
            let y = place(&mut taken, x, tip.1, 34.0, 9.0, Self::side(w) - 9.0);
            out.push(Prim::Rect {
                x: x - 2.0,
                y: y - 8.0,
                w: 36.0,
                h: 16.0,
                color: css(c.c.bg),
            });
            text(out, name, x, y, color, TextAlign::Left);
        }
    }

    /// 三個鏡頭各自的左上角、邊長、整張高
    fn lenses(w: f64) -> ([(f64, f64); 3], f64, f64) {
        let cols = if w < NARROW { 2 } else { 3 };
        let side = (w / cols as f64 - 6.0).clamp(1.0, 240.0);
        let step = w / cols as f64;
        let mut pos = [(0.0, 0.0); 3];
        for (i, p) in pos.iter_mut().enumerate() {
            let (row, col) = (i / cols, i % cols);
            let in_row = cols.min(3 - row * cols);
            let left = (w - in_row as f64 * step) / 2.0 + (step - side) / 2.0;
            *p = (
                left + col as f64 * step,
                LENS_TITLE + row as f64 * (side + LENS_TITLE + 6.0),
            );
        }
        (pos, side, pos[2].1 + side + 4.0)
    }

    fn draw_lenses(&self, w: f64, c: &WaveColors, m: &dyn TextMeasurer, out: &mut Vec<Prim>) {
        let (pos, side, _) = Self::lenses(w);
        // 三張同一個比例，位置才能互相比
        let ext = self
            .lens
            .iter()
            .flat_map(|&l| self.words.iter().map(move |w| apply(l, w.1)))
            .fold(1.0f64, |m, p| m.max(p[0].abs()).max(p[1].abs()));
        let font = make_font(FONT, "sans-serif", None);
        for (at, (&(x0, y0), name)) in pos
            .iter()
            .zip(["Q（我找什麼）", "K（我是什麼）", "V（我給什麼）"])
            .enumerate()
        {
            let mid = (x0 + side / 2.0, y0 + side / 2.0);
            text(
                out,
                name,
                mid.0,
                y0 - LENS_TITLE / 2.0,
                c.c.muted,
                TextAlign::Center,
            );
            frame(out, x0, y0, side, side, c.c.line);
            segment(out, (x0, mid.1), (x0 + side, mid.1), c.c.line, 1.0, false);
            segment(out, (mid.0, y0), (mid.0, y0 + side), c.c.line, 1.0, false);
            let unit = (side / 2.0 - 18.0).max(1.0) / ext;
            let mut taken: Vec<(f64, f64, f64)> = Vec::new();
            for (i, (word, v)) in self.words.iter().enumerate() {
                let v = apply(self.lens[at], *v);
                let (px, py) = (mid.0 + v[0] * unit, mid.1 - v[1] * unit);
                // 這一段選的兩個字：查詢在 Q、被看的在 K
                let picked = (at == 0 && i == self.who[0]) || (at == 1 && i == self.who[1]);
                let color = if picked { c.c.accent } else { c.c.fg };
                dot_at(out, px, py, if picked { 5.0 } else { 3.0 }, color);
                let tw = m.measure(word, &font).width;
                let x = (px + 5.0).min(x0 + side - tw - 2.0).max(x0 + 2.0);
                let y = place(&mut taken, x, py - 8.0, tw, y0 + 8.0, y0 + side - 8.0);
                text(out, word.clone(), x, y, color, TextAlign::Left);
            }
        }
    }
}

impl Panel for Transform {
    fn parts(&self) -> Vec<Part> {
        let slide =
            |key: &str, label: &str, lo: f64, hi: f64, step: f64, v: f64, unit: &str| Knob::Slide {
                key: key.into(),
                label: label.into(),
                lo,
                hi,
                step,
                v,
                text: format!("{}{unit}", num(v, 2)),
            };
        let cell = |key: &str, label: &str, v: f64| slide(key, label, -3.0, 3.0, 0.1, v, "");
        let mut second = vec![Knob::Pick {
            key: "kind".into(),
            label: "種類".into(),
            options: vec!["旋轉".into(), "縮放".into(), "投影".into()],
            at: self.kind,
        }];
        match self.kind {
            0 => second.push(slide("angle", "角度", -180.0, 180.0, 5.0, self.angle, "°")),
            1 => second.extend([
                slide("sx", "左右幾倍", 0.2, 3.0, 0.1, self.scale[0], "×"),
                slide("sy", "上下幾倍", 0.2, 3.0, 0.1, self.scale[1], "×"),
            ]),
            _ => second.push(slide(
                "dir",
                "壓到哪條線",
                0.0,
                175.0,
                5.0,
                self.line_at,
                "°",
            )),
        }
        let preset = self.preset();
        let long = apply(preset, PROBE);
        let names: Vec<String> = self.words.iter().map(|w| w.0.clone()).collect();
        let pick = |key: &str, label: &str, at: usize| Knob::Pick {
            key: key.into(),
            label: label.into(),
            options: names.clone(),
            at,
        };
        let [from, to] = self.who;
        vec![
            Part {
                knobs: vec![
                    cell("a", "左上", self.free[0][0]),
                    cell("b", "右上", self.free[0][1]),
                    cell("c", "左下", self.free[1][0]),
                    cell("d", "右下", self.free[1][1]),
                    Knob::Press {
                        key: "reset".into(),
                        label: "回到原樣".into(),
                    },
                ],
                lines: vec![
                    line("矩陣", show(self.free), Tone::Plain),
                    line("行列式 det", num(det(self.free), 2), Tone::Plain),
                    area(self.free),
                ],
            },
            Part {
                knobs: second,
                lines: vec![
                    line("矩陣", show(preset), Tone::Plain),
                    area(preset),
                    line(
                        "(1, 1) 的長度",
                        format!(
                            "{} → {}",
                            num(PROBE[0].hypot(PROBE[1]), 2),
                            num(long[0].hypot(long[1]), 2)
                        ),
                        Tone::Plain,
                    ),
                ],
            },
            Part {
                knobs: vec![pick("from", "誰看", from), pick("to", "看誰", to)],
                lines: vec![self.looks(from, to), self.looks(to, from)],
            },
        ]
    }

    fn height(&self, part: usize, w: f64) -> f64 {
        match part {
            0 | 1 => Self::side(w),
            2 => Self::lenses(w).2,
            _ => 0.0,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => self.warp(w, self.free, false, c, &mut out),
            1 => self.warp(w, self.preset(), true, c, &mut out),
            2 => self.draw_lenses(w, c, m, &mut out),
            _ => {}
        }
        out
    }

    fn down(&mut self, _: usize, _: f64, _: f64, _: f64) -> bool {
        false
    }

    fn set(&mut self, key: &str, v: f64) {
        // 滑桿一格 0.1，不留 0.30000000000000004
        let tenth = |lo: f64, hi: f64| ((v * 10.0).round() / 10.0).clamp(lo, hi);
        let at = |n: usize| (v.max(0.0) as usize).min(n - 1);
        match key {
            "a" => self.free[0][0] = tenth(-3.0, 3.0),
            "b" => self.free[0][1] = tenth(-3.0, 3.0),
            "c" => self.free[1][0] = tenth(-3.0, 3.0),
            "d" => self.free[1][1] = tenth(-3.0, 3.0),
            "reset" => self.free = IDENTITY,
            "kind" => self.kind = at(3),
            "angle" => self.angle = v.clamp(-180.0, 180.0),
            "sx" => self.scale[0] = tenth(0.2, 3.0),
            "sy" => self.scale[1] = tenth(0.2, 3.0),
            "dir" => self.line_at = v.clamp(0.0, 175.0),
            "from" => self.who[0] = at(self.words.len()),
            "to" => self.who[1] = at(self.words.len()),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({
            "a": self.free[0][0], "b": self.free[0][1],
            "c": self.free[1][0], "d": self.free[1][1],
            "kind": self.kind,
            "angle": self.angle,
            "sx": self.scale[0], "sy": self.scale[1],
            "dir": self.line_at,
            "from": self.who[0], "to": self.who[1],
        })
    }

    fn load(&mut self, v: &Value) {
        for key in [
            "a", "b", "c", "d", "kind", "angle", "sx", "sy", "dir", "from", "to",
        ] {
            if let Some(x) = v[key].as_f64() {
                self.set(key, x);
            }
        }
    }

    fn seen(&self) -> Vec<String> {
        let say = |m: Mat| {
            let a = area(m);
            format!(
                "{}，det {}，{} {}",
                show(m),
                num(det(m), 2),
                a.label,
                a.value
            )
        };
        let [from, to] = self.who;
        let (ab, ba) = (self.looks(from, to), self.looks(to, from));
        vec![
            format!("自己拉的矩陣 {}", say(self.free)),
            format!(
                "{} {}",
                ["旋轉", "縮放", "投影"][self.kind],
                say(self.preset())
            ),
            format!("{} {}、{} {}", ab.label, ab.value, ba.label, ba.value),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    /// 跟課裡 math-03 同一組示意數字
    fn lesson() -> Math {
        let words = [
            ("貓", [1.0, 0.0]),
            ("魚", [0.0, 1.0]),
            ("狗", [1.0, 0.5]),
            ("車", [-1.0, 0.5]),
            ("船", [-0.5, 1.0]),
            ("的", [0.5, -1.0]),
        ];
        let words: Vec<Value> = words.iter().map(|(w, v)| json!({"w": w, "v": v})).collect();
        let params = json!({
            "words": words,
            "q": [[1, 2], [0, 1]], "k": [[2, 0], [1, 1]], "v": [[1, -1], [1, 1]],
        });
        Math::new("transform", &params).unwrap()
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
        let mut m = lesson();
        m.set("a", 2.0);
        m.set("d", 3.0);
        assert_eq!(values(&m, 0), ["[[2, 0], [0, 3]]", "6", "6"]);
        assert_eq!(values(&m, 2), ["0", "5"]);
    }

    #[test]
    fn flip_flatten_and_length() {
        let mut m = lesson();
        m.set("a", -1.0);
        assert_eq!(values(&m, 0)[2], "1（翻面）");
        // 旋轉不改長度
        assert_eq!(values(&m, 1)[2], "1.41 → 1.41");
        m.set("kind", 2.0);
        m.set("dir", 30.0);
        assert_eq!(values(&m, 1)[1], "0（壓扁了）");
        assert_eq!(m.parts()[1].lines[1].tone, Tone::Bad);
        m.set("reset", 0.0);
        assert_eq!(values(&m, 0)[1], "1");
    }

    #[test]
    fn labels_stay_off_the_shape() {
        let p = lesson().prims(0, 330.0, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
        let at = |name: &str| {
            p.iter().find_map(|p| match p {
                Prim::Text { text, x, .. } if text == name => Some(*x),
                _ => None,
            })
        };
        // 原樣時 F 在 y 軸右邊：(0,1) 整串字在軸左邊
        assert!(at("(0,1)").unwrap() + 34.0 <= 165.0);
        assert!(at("(1,0)").unwrap() > 165.0);
    }

    #[test]
    fn keeps_state_and_draws_inside() {
        let mut m = lesson();
        for (key, v) in [
            ("a", 3.0),
            ("b", 3.0),
            ("c", -3.0),
            ("kind", 1.0),
            ("to", 5.0),
        ] {
            m.set(key, v);
        }
        let mut n = lesson();
        n.load(&m.save());
        assert_eq!(n.save(), m.save());
        for w in [330.0, 800.0] {
            for part in 0..3 {
                let h = m.height(part, w);
                let prims = m.prims(part, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                let all = format!("{prims:?}");
                assert!(!prims.is_empty() && !all.contains("NaN") && !all.contains("inf"));
                for p in &prims {
                    if let Prim::Stroke { path, .. } = p {
                        for op in path {
                            if let PathOp::MoveTo(x, y) | PathOp::LineTo(x, y) = *op {
                                assert!((-1.0..=w + 1.0).contains(&x), "x {x}");
                                assert!((-1.0..=h + 1.0).contains(&y), "y {y}");
                            }
                        }
                    }
                }
            }
        }
        assert!(Math::new("transform", &json!({"words": []})).is_none());
    }
}
