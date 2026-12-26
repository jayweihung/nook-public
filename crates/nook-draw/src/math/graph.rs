//! 連鎖律和計算圖（math-07）：L=(a·b+c)² 往前算、一個節點一個節點往回算、和改一點點重算對照。
use super::*;

/// 葉子拉得到的範圍
const RANGE: f64 = 10.0;
/// 梯度檢查把 a 加多少
const NUDGE: f64 = 0.001;
const BOX_H: f64 = 62.0;
const GRAPH_H: f64 = 212.0;
const CHECK_H: f64 = 132.0;

const A: usize = 0;
const B: usize = 1;
const C: usize = 2;
const E: usize = 3;
const D: usize = 4;
const L: usize = 5;
const NAMES: [&str; 6] = ["a", "b", "c", "e＝a×b", "d＝e+c", "L＝d²"];
/// 往回的順序
const ORDER: [usize; 6] = [L, D, E, C, A, B];
/// (第幾欄, 上緣)
const AT: [(usize, f64); 6] = [
    (0, 4.0),
    (0, 74.0),
    (0, 144.0),
    (1, 39.0),
    (2, 91.0),
    // 比 d 低一截：欄距只有 12px，並排的話箭頭只剩一個頭
    (3, 144.0),
];
const EDGES: [(usize, usize); 5] = [(A, E), (B, E), (E, D), (C, D), (D, L)];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Graph {
    leaf: [f64; 3],
    /// 往回亮了幾個節點
    lit: usize,
}

fn forward([a, b, c]: [f64; 3]) -> [f64; 6] {
    let e = a * b;
    let d = e + c;
    [a, b, c, e, d, d * d]
}

fn backward(v: &[f64; 6]) -> [f64; 6] {
    let d = 2.0 * v[D];
    [d * v[B], d * v[A], d, d, d, 1.0]
}

fn show(v: f64) -> String {
    num(v, 2)
}

/// 負數乘的時候加括號
fn factor(v: f64) -> String {
    if v < 0.0 {
        format!("({})", show(v))
    } else {
        show(v)
    }
}

/// 節點框的左上角和寬
fn node(w: f64, i: usize) -> (f64, f64, f64) {
    let column = (w - 8.0) / 4.0;
    let wide = (column - 12.0).clamp(1.0, 96.0);
    let (col, y) = AT[i];
    (4.0 + column * col as f64 + (column - wide) / 2.0, y, wide)
}

impl Graph {
    pub(super) fn new() -> Graph {
        // 課裡的題目
        Graph {
            leaf: [2.0, -3.0, 10.0],
            lit: 0,
        }
    }

    fn values(&self) -> [f64; 6] {
        forward(self.leaf)
    }

    /// 這個節點的梯度是怎麼乘出來的
    fn rule(&self, i: usize) -> String {
        let v = self.values();
        let g = backward(&v);
        match i {
            L => "dL/dL＝1".into(),
            D => format!("dL/dd＝2×d＝2×{}＝{}", factor(v[D]), show(g[D])),
            E => format!("加法照傳：dL/de＝{}×1＝{}", factor(g[D]), show(g[E])),
            C => format!("加法照傳：dL/dc＝{}×1＝{}", factor(g[D]), show(g[C])),
            A => format!(
                "乘法乘另一邊：dL/da＝{}×b＝{}×{}＝{}",
                factor(g[E]),
                factor(g[E]),
                factor(v[B]),
                show(g[A])
            ),
            _ => format!(
                "乘法乘另一邊：dL/db＝{}×a＝{}×{}＝{}",
                factor(g[E]),
                factor(g[E]),
                factor(v[A]),
                show(g[B])
            ),
        }
    }

    /// (改一點點重算的斜率, 反向傳播算的)
    fn check(&self) -> (f64, f64) {
        let mut nudged = self.leaf;
        nudged[A] += NUDGE;
        let numeric = (forward(nudged)[L] - self.values()[L]) / NUDGE;
        (numeric, backward(&self.values())[A])
    }

    fn draw_graph(&self, w: f64, grads: usize, c: &WaveColors, out: &mut Vec<Prim>) {
        let v = self.values();
        let g = backward(&v);
        for (from, to) in EDGES {
            let (x0, y0, wide) = node(w, from);
            let (x1, y1, _) = node(w, to);
            arrow(
                out,
                (x0 + wide, y0 + BOX_H / 2.0),
                (x1, y1 + BOX_H / 2.0),
                c.c.muted,
                1.5,
                false,
            );
        }
        for i in 0..6 {
            let (x, y, wide) = node(w, i);
            let mid = x + wide / 2.0;
            let turn = ORDER.iter().position(|&n| n == i).unwrap_or(0);
            let shown = turn < grads;
            fill(out, x, y, wide, BOX_H, mix(c.c.bg, c.c.line, 0.35));
            if shown && turn + 1 == grads {
                frame_w(out, x, y, wide, BOX_H, c.x, 2.0);
            } else {
                frame(out, x, y, wide, BOX_H, c.c.line);
            }
            text(out, NAMES[i], mid, y + 12.0, c.c.muted, TextAlign::Center);
            text(out, show(v[i]), mid, y + 31.0, c.z, TextAlign::Center);
            if shown {
                let label = format!("梯度 {}", show(g[i]));
                text(out, label, mid, y + 50.0, c.x, TextAlign::Center);
            }
        }
    }

    fn draw_check(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let (numeric, exact) = self.check();
        let max = numeric.abs().max(exact.abs()).max(1e-9);
        let half = (w / 2.0 - 16.0).max(1.0);
        let mid = w / 2.0;
        let rows = [
            (
                format!("a 加 {NUDGE} 重算：ΔL÷{NUDGE}＝{}", num(numeric, 3)),
                numeric,
                c.c.accent,
            ),
            (format!("反向傳播：dL/da＝{}", num(exact, 3)), exact, c.x),
        ];
        for (i, (label, v, color)) in rows.into_iter().enumerate() {
            let y = 8.0 + 62.0 * i as f64;
            text(out, label, 8.0, y + 8.0, c.c.fg, TextAlign::Left);
            let end = mid + half * v / max;
            fill(out, mid.min(end), y + 22.0, (end - mid).abs(), 20.0, color);
            segment(out, (mid, y + 18.0), (mid, y + 46.0), c.c.muted, 1.0, false);
        }
    }
}

impl Panel for Graph {
    fn parts(&self) -> Vec<Part> {
        let slide = |i: usize| Knob::Slide {
            key: NAMES[i].into(),
            label: NAMES[i].into(),
            lo: -RANGE,
            hi: RANGE,
            step: 0.5,
            v: self.leaf[i],
            text: show(self.leaf[i]),
        };
        let v = self.values();
        let second = match self.lit {
            0 => vec![line("按「往回一步」", "從 L 開始", Tone::Plain)],
            n => ORDER[..n]
                .iter()
                .enumerate()
                .map(|(k, &i)| line(&format!("第 {} 步", k + 1), self.rule(i), Tone::Plain))
                .collect(),
        };
        let (numeric, exact) = self.check();
        // 差距隨數字大小看
        let close = (numeric - exact).abs() <= 0.02 * exact.abs().max(1.0);
        vec![
            Part {
                knobs: vec![slide(A), slide(B), slide(C)],
                lines: vec![
                    line("e＝a×b", show(v[E]), Tone::Plain),
                    line("d＝e+c", show(v[D]), Tone::Plain),
                    line("L＝d²", show(v[L]), Tone::Plain),
                ],
            },
            Part {
                knobs: vec![
                    Knob::Press {
                        key: "back".into(),
                        label: "往回一步".into(),
                    },
                    Knob::Press {
                        key: "again".into(),
                        label: "重來".into(),
                    },
                ],
                lines: second,
            },
            Part {
                knobs: Vec::new(),
                lines: vec![
                    line("改一點點重算", num(numeric, 3), Tone::Plain),
                    line(
                        "反向傳播",
                        num(exact, 3),
                        if close { Tone::Good } else { Tone::Plain },
                    ),
                ],
            },
        ]
    }

    fn height(&self, part: usize, _w: f64) -> f64 {
        match part {
            2 => CHECK_H,
            _ => GRAPH_H,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => self.draw_graph(w, 0, c, &mut out),
            1 => self.draw_graph(w, self.lit, c, &mut out),
            2 => self.draw_check(w, c, &mut out),
            _ => {}
        }
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "a" => self.leaf[A] = v.clamp(-RANGE, RANGE),
            "b" => self.leaf[B] = v.clamp(-RANGE, RANGE),
            "c" => self.leaf[C] = v.clamp(-RANGE, RANGE),
            "back" => self.lit = (self.lit + 1).min(ORDER.len()),
            "again" => self.lit = 0,
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({ "leaf": self.leaf, "lit": self.lit })
    }

    fn load(&mut self, v: &Value) {
        for (i, key) in NAMES[..3].iter().enumerate() {
            if let Some(x) = v["leaf"][i].as_f64() {
                self.set(key, x);
            }
        }
        if let Some(n) = v["lit"].as_u64() {
            self.lit = (n as usize).min(ORDER.len());
        }
    }

    fn seen(&self) -> Vec<String> {
        let v = self.values();
        let [a, b, c] = self.leaf;
        let mut out = vec![format!(
            "a={}、b={}、c={}：e={}、d={}、L={}",
            show(a),
            show(b),
            show(c),
            show(v[E]),
            show(v[D]),
            show(v[L])
        )];
        out.push(match self.lit {
            0 => "還沒往回算".into(),
            n => format!("往回算了 {n} 步，最後一步 {}", self.rule(ORDER[n - 1])),
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    fn new() -> Math {
        Math::new("graph", &Value::Null).unwrap()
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
        assert_eq!(values(&new(), 0), ["-6", "4", "16"]);
        assert_eq!(
            backward(&forward([2.0, -3.0, 10.0]))[..3],
            [-24.0, 16.0, 8.0]
        );
        assert_eq!(values(&new(), 2), ["-23.991", "-24"]);
    }

    #[test]
    fn back_one_step_at_a_time() {
        let mut m = new();
        for _ in 0..9 {
            m.set("back", 0.0);
        }
        let steps = values(&m, 1);
        assert_eq!(steps.len(), 6);
        assert!(steps[4].ends_with("8×(-3)＝-24"), "{}", steps[4]);
        assert!(steps[5].ends_with("8×2＝16"), "{}", steps[5]);
        let mut n = new();
        n.load(&m.save());
        assert_eq!(n.save(), m.save());
        m.set("again", 0.0);
        assert_eq!(values(&m, 1), ["從 L 開始"]);
    }

    #[test]
    fn every_arrow_shows_its_line() {
        for (from, to) in EDGES {
            let (x0, y0, wide) = node(330.0, from);
            let (x1, y1, _) = node(330.0, to);
            // 箭頭的頭 11px，線至少再露一倍
            assert!((x1 - x0 - wide).hypot(y1 - y0) >= 33.0, "{from}→{to}");
        }
    }

    #[test]
    fn draws_at_the_ends_of_the_sliders() {
        let mut m = new();
        for x in [-RANGE, 0.0, RANGE] {
            for key in ["a", "b", "c"] {
                m.set(key, x);
            }
            m.set("back", 0.0);
            for w in [330.0, 800.0] {
                for part in 0..3 {
                    let p = m.prims(part, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                    let all = format!("{p:?}");
                    assert!(!all.contains("NaN") && !all.contains("inf"), "{x} {part}");
                }
            }
        }
    }
}
