//! 矩陣乘（math-02）：點格子改數字、點結果看哪一列乘哪一行；形狀合不合；數線性層的參數。
use super::*;

/// 小矩陣最多幾列幾行
const MAX: usize = 4;
/// 可以點的格子
const CELL: f64 = 44.0;
const GAP: f64 = 24.0;
/// 矩陣上面寫名字的那一條
const TITLE: f64 = 22.0;
/// 第二段示意形狀的格子
const SMALL: f64 = 20.0;
const PARAM_H: f64 = 250.0;
/// d_in、d_out 的滑桿：64 的倍數，768 和 3072 都拉得到
const D_STEP: f64 = 64.0;
const D_MAX: f64 = 4096.0;

type Grid = [[i32; MAX]; MAX];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Matmul {
    a: Grid,
    b: Grid,
    /// 第一段是幾乘幾的方陣
    n: usize,
    /// 正在改的格子：(0＝A／1＝B, 列, 行)
    edit: (usize, usize, usize),
    /// 看哪一格結果
    out: (usize, usize),
    /// 第二段：A 是 m×k，B 是 k2×n
    shape: [usize; 4],
    d_in: u32,
    d_out: u32,
    bias: bool,
}

/// 千分位
fn thousands(v: u64) -> String {
    let s = v.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

impl Matmul {
    pub(super) fn new() -> Matmul {
        // 左上 2×2 是課裡的例子：第一行乘出來是 (17, 39)
        let a = [[1, 2, 0, 1], [3, 4, 1, 0], [0, 1, 2, 1], [1, 0, 1, 3]];
        let b = [[5, 7, 1, 0], [6, 8, 0, 1], [1, 0, 2, 1], [0, 1, 1, 2]];
        Matmul {
            a,
            b,
            n: 2,
            edit: (0, 0, 0),
            out: (0, 0),
            shape: [2, 3, 3, 4],
            d_in: 512,
            d_out: 512,
            bias: true,
        }
    }

    fn at(&self, i: usize, j: usize) -> i32 {
        (0..self.n).map(|k| self.a[i][k] * self.b[k][j]).sum()
    }

    /// 例如 `1·5+2·6=17`
    fn formula(&self) -> String {
        let (i, j) = self.out;
        let neg = |v: i32| {
            if v < 0 {
                format!("({v})")
            } else {
                v.to_string()
            }
        };
        let terms: Vec<String> = (0..self.n)
            .map(|k| format!("{}·{}", neg(self.a[i][k]), neg(self.b[k][j])))
            .collect();
        format!("{}={}", terms.join("+"), self.at(i, j))
    }

    /// 三個矩陣的左上角（A、B、結果）、格子大小、整張高
    fn layout(&self, w: f64) -> ([(f64, f64); 3], f64, f64) {
        let cell = (w / self.n as f64).clamp(1.0, CELL);
        let side = cell * self.n as f64;
        let per_row = [3usize, 2, 1]
            .into_iter()
            .find(|&c| c as f64 * side + (c - 1) as f64 * GAP <= w)
            .unwrap_or(1);
        let mut pos = [(0.0, 0.0); 3];
        for (i, p) in pos.iter_mut().enumerate() {
            let row = i / per_row;
            let in_row = per_row.min(3 - row * per_row);
            let left = (w - in_row as f64 * side - (in_row - 1) as f64 * GAP) / 2.0;
            *p = (
                left + (i % per_row) as f64 * (side + GAP),
                TITLE + row as f64 * (side + TITLE + 8.0),
            );
        }
        (pos, cell, pos[2].1 + side + 4.0)
    }

    fn fits(&self) -> bool {
        self.shape[1] == self.shape[2]
    }

    fn shape_text(&self) -> String {
        let [m, k, k2, n] = self.shape;
        if self.fits() {
            format!("({m}×{k})({k2}×{n}) → {m}×{n}")
        } else {
            format!("k 不一樣：{k} ≠ {k2}")
        }
    }

    fn weights(&self) -> u64 {
        u64::from(self.d_in) * u64::from(self.d_out)
    }

    fn total(&self) -> u64 {
        self.weights() + if self.bias { u64::from(self.d_out) } else { 0 }
    }

    fn draw_cells(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let (pos, cell, _) = self.layout(w);
        let (oi, oj) = self.out;
        let titles = ["A", "× B", "= 結果"];
        for (which, &(x0, y0)) in pos.iter().enumerate() {
            text(
                out,
                titles[which],
                x0,
                y0 - TITLE / 2.0,
                c.c.muted,
                TextAlign::Left,
            );
            for i in 0..self.n {
                for j in 0..self.n {
                    let (x, y) = (x0 + j as f64 * cell, y0 + i as f64 * cell);
                    // 用到的那一列、那一行、和結果那一格
                    let used = match which {
                        0 => i == oi,
                        1 => j == oj,
                        _ => (i, j) == self.out,
                    };
                    if used {
                        fill(out, x, y, cell, cell, mix(c.c.bg, c.c.accent, 0.28));
                    }
                    frame(out, x + 1.0, y + 1.0, cell - 2.0, cell - 2.0, c.c.line);
                    // 正在改的格子：粗框（不只靠顏色）
                    if which < 2 && self.edit == (which, i, j) {
                        frame_w(out, x + 3.0, y + 3.0, cell - 6.0, cell - 6.0, c.z, 2.5);
                    }
                    let v = match which {
                        0 => self.a[i][j],
                        1 => self.b[i][j],
                        _ => self.at(i, j),
                    };
                    let (tx, ty) = (x + cell / 2.0, y + cell / 2.0);
                    text(out, v.to_string(), tx, ty, c.c.fg, TextAlign::Center);
                }
            }
        }
    }

    fn draw_shapes(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let [m, k, k2, n] = self.shape;
        let fits = self.fits();
        let mut blocks = vec![("A", m, k), ("B", k2, n)];
        if fits {
            blocks.push(("結果", m, n));
        }
        // 放不下就整排縮小
        let cols: usize = blocks.iter().map(|b| b.2).sum();
        let gaps = (blocks.len() - 1) as f64 * GAP;
        let cell = ((w - gaps - 8.0) / cols as f64).clamp(1.0, SMALL);
        let mut x = (w - cols as f64 * cell - gaps) / 2.0;
        for (at, (name, rows, cols)) in blocks.into_iter().enumerate() {
            let width = cols as f64 * cell;
            let mid = x + width / 2.0;
            text(
                out,
                format!("{rows}×{cols}"),
                mid,
                TITLE / 2.0,
                c.c.fg,
                TextAlign::Center,
            );
            for i in 0..rows {
                for j in 0..cols {
                    let (cx, cy) = (x + j as f64 * cell, TITLE + i as f64 * cell);
                    // 要對齊的兩邊：A 的行、B 的列
                    let k_side = (at == 0 && i == 0) || (at == 1 && j == 0);
                    if k_side {
                        let color = if fits { c.c.accent } else { c.x };
                        fill(out, cx, cy, cell, cell, mix(c.c.bg, color, 0.4));
                    }
                    frame(out, cx + 1.0, cy + 1.0, cell - 2.0, cell - 2.0, c.c.muted);
                }
            }
            let below = TITLE + MAX as f64 * SMALL + 14.0;
            text(out, name, mid, below, c.c.muted, TextAlign::Center);
            x += width + GAP;
        }
        let (label, color) = if fits {
            (self.shape_text(), c.c.accent)
        } else {
            (format!("✕ {}", self.shape_text()), c.x)
        };
        let y = TITLE + MAX as f64 * SMALL + 40.0;
        text(out, label, w / 2.0, y, color, TextAlign::Center);
    }

    fn draw_params(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        // W 畫成 d_in 列 × d_out 行的長方形，邊長照數字（開根號，64 和 4096 都看得到）
        let side = |d: u32, max: f64| (f64::from(d) / D_MAX).sqrt() * max;
        let (bw, bh) = (side(self.d_out, w - 130.0), side(self.d_in, 140.0));
        let (x, y) = (60.0, TITLE + 4.0);
        text(out, "權重 W", x, TITLE / 2.0, c.c.muted, TextAlign::Left);
        fill(out, x, y, bw, bh, mix(c.c.bg, c.c.accent, 0.35));
        frame_w(out, x, y, bw, bh, c.c.accent, 1.5);
        text(
            out,
            self.d_in.to_string(),
            x - 6.0,
            y + bh / 2.0,
            c.c.fg,
            TextAlign::Right,
        );
        let below = y + bh + 12.0;
        text(
            out,
            self.d_out.to_string(),
            x + bw / 2.0,
            below,
            c.c.fg,
            TextAlign::Center,
        );
        let by = below + 16.0;
        if self.bias {
            fill(out, x, by, bw, 10.0, mix(c.c.bg, c.z, 0.5));
            frame_w(out, x, by, bw, 10.0, c.z, 1.5);
            text(out, "b", x - 6.0, by + 5.0, c.c.fg, TextAlign::Right);
        }
        let sum = if self.bias {
            format!(
                "{} + {}",
                thousands(self.weights()),
                thousands(self.d_out.into())
            )
        } else {
            thousands(self.weights())
        };
        text(
            out,
            sum,
            w / 2.0,
            PARAM_H - 34.0,
            c.c.muted,
            TextAlign::Center,
        );
        let total = format!("＝ {} 個參數", thousands(self.total()));
        text(
            out,
            total,
            w / 2.0,
            PARAM_H - 14.0,
            c.c.fg,
            TextAlign::Center,
        );
    }
}

impl Panel for Matmul {
    fn parts(&self) -> Vec<Part> {
        let (which, i, j) = self.edit;
        let grid = if which == 0 { &self.a } else { &self.b };
        let slide = |key: &str, label: &str, lo: f64, hi: f64, step: f64, v: f64| Knob::Slide {
            key: key.into(),
            label: label.into(),
            lo,
            hi,
            step,
            v,
            text: num(v, 0),
        };
        let dim = |at: usize, key: &str, label: &str| {
            slide(key, label, 1.0, MAX as f64, 1.0, self.shape[at] as f64)
        };
        let name = if which == 0 { "A" } else { "B" };
        let cell = format!("{name} 第 {} 列第 {} 行", i + 1, j + 1);
        vec![
            Part {
                knobs: vec![
                    Knob::Pick {
                        key: "n".into(),
                        label: "大小".into(),
                        options: (2..=MAX).map(|n| format!("{n}×{n}")).collect(),
                        at: self.n - 2,
                    },
                    slide("val", &cell, -9.0, 9.0, 1.0, f64::from(grid[i][j])),
                ],
                lines: vec![line(
                    &format!("結果第 {} 列第 {} 行", self.out.0 + 1, self.out.1 + 1),
                    self.formula(),
                    Tone::Plain,
                )],
            },
            Part {
                knobs: vec![
                    dim(0, "m", "A 的列 m"),
                    dim(1, "k", "A 的行 k"),
                    dim(2, "k2", "B 的列 k"),
                    dim(3, "cols", "B 的行 n"),
                ],
                lines: vec![line(
                    "形狀",
                    self.shape_text(),
                    if self.fits() { Tone::Good } else { Tone::Bad },
                )],
            },
            Part {
                knobs: vec![
                    slide("d_in", "d_in", D_STEP, D_MAX, D_STEP, self.d_in.into()),
                    slide("d_out", "d_out", D_STEP, D_MAX, D_STEP, self.d_out.into()),
                    Knob::Pick {
                        key: "bias".into(),
                        label: "bias".into(),
                        options: vec!["沒有 bias".into(), "有 bias".into()],
                        at: usize::from(self.bias),
                    },
                    Knob::Press {
                        key: "ffn".into(),
                        label: "GPT-2 的 FFN 第一層".into(),
                    },
                ],
                lines: vec![line("參數量", thousands(self.total()), Tone::Plain)],
            },
        ]
    }

    fn height(&self, part: usize, w: f64) -> f64 {
        match part {
            0 => self.layout(w).2,
            1 => TITLE + MAX as f64 * SMALL + 54.0,
            2 => PARAM_H,
            _ => 0.0,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => self.draw_cells(w, c, &mut out),
            1 => self.draw_shapes(w, c, &mut out),
            2 => self.draw_params(w, c, &mut out),
            _ => {}
        }
        out
    }

    fn tap(&mut self, part: usize, w: f64, x: f64, y: f64) {
        if part != 0 {
            return;
        }
        let (pos, cell, _) = self.layout(w);
        for (which, &(x0, y0)) in pos.iter().enumerate() {
            let (j, i) = ((x - x0) / cell, (y - y0) / cell);
            let inside = |v: f64| v >= 0.0 && v < self.n as f64;
            if inside(i) && inside(j) {
                let (i, j) = (i as usize, j as usize);
                match which {
                    0 => (self.edit, self.out.0) = ((0, i, j), i),
                    1 => (self.edit, self.out.1) = ((1, i, j), j),
                    _ => self.out = (i, j),
                }
                return;
            }
        }
    }

    fn set(&mut self, key: &str, v: f64) {
        let dim = v.round().clamp(1.0, MAX as f64) as usize;
        let d = ((v / D_STEP).round() * D_STEP).clamp(D_STEP, D_MAX) as u32;
        match key {
            "n" => {
                self.n = (v.round().max(0.0) as usize + 2).min(MAX);
                let last = self.n - 1;
                self.edit = (self.edit.0, self.edit.1.min(last), self.edit.2.min(last));
                self.out = (self.out.0.min(last), self.out.1.min(last));
            }
            "val" => {
                let (which, i, j) = self.edit;
                let grid = if which == 0 { &mut self.a } else { &mut self.b };
                grid[i][j] = v.round().clamp(-9.0, 9.0) as i32;
            }
            "m" => self.shape[0] = dim,
            "k" => self.shape[1] = dim,
            "k2" => self.shape[2] = dim,
            "cols" => self.shape[3] = dim,
            "d_in" => self.d_in = d,
            "d_out" => self.d_out = d,
            "bias" => self.bias = v >= 0.5,
            "ffn" => (self.d_in, self.d_out, self.bias) = (768, 3072, true),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({
            "a": self.a,
            "b": self.b,
            "n": self.n,
            "edit": [self.edit.0, self.edit.1, self.edit.2],
            "out": [self.out.0, self.out.1],
            "shape": self.shape,
            "d_in": self.d_in,
            "d_out": self.d_out,
            "bias": self.bias,
        })
    }

    fn load(&mut self, v: &Value) {
        let grid = |v: &Value, g: &mut Grid| {
            for (i, row) in g.iter_mut().enumerate() {
                for (j, x) in row.iter_mut().enumerate() {
                    if let Some(n) = v[i][j].as_i64() {
                        *x = n.clamp(-9, 9) as i32;
                    }
                }
            }
        };
        grid(&v["a"], &mut self.a);
        grid(&v["b"], &mut self.b);
        if let Some(n) = v["n"].as_u64() {
            self.set("n", n as f64 - 2.0);
        }
        let last = self.n - 1;
        let at = |v: &Value, max: usize| v.as_u64().map_or(0, |x| (x as usize).min(max));
        if v["edit"].is_array() {
            let e = &v["edit"];
            self.edit = (at(&e[0], 1), at(&e[1], last), at(&e[2], last));
        }
        if v["out"].is_array() {
            self.out = (at(&v["out"][0], last), at(&v["out"][1], last));
        }
        for (i, key) in ["m", "k", "k2", "cols"].into_iter().enumerate() {
            if let Some(x) = v["shape"][i].as_f64() {
                self.set(key, x);
            }
        }
        for key in ["d_in", "d_out"] {
            if let Some(x) = v[key].as_f64() {
                self.set(key, x);
            }
        }
        if let Some(b) = v["bias"].as_bool() {
            self.bias = b;
        }
    }

    fn seen(&self) -> Vec<String> {
        let rows = |g: &Grid| {
            let rows: Vec<String> = (0..self.n)
                .map(|i| format!("{:?}", &g[i][..self.n]))
                .collect();
            format!("[{}]", rows.join(", "))
        };
        vec![
            format!(
                "A={}、B={}；結果第 {} 列第 {} 行：{}",
                rows(&self.a),
                rows(&self.b),
                self.out.0 + 1,
                self.out.1 + 1,
                self.formula()
            ),
            format!("形狀：{}", self.shape_text()),
            format!(
                "線性層 {}→{}，{} bias：{} 個參數",
                self.d_in,
                self.d_out,
                if self.bias { "有" } else { "沒有" },
                thousands(self.total())
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    fn new() -> Math {
        Math::new("matmul", &Value::Null).unwrap()
    }

    fn value(m: &Math, part: usize) -> String {
        m.parts()[part].lines[0].value.clone()
    }

    #[test]
    fn quiz_numbers() {
        let mut m = new();
        assert_eq!(value(&m, 0), "1·5+2·6=17");
        let Kind::Matmul(x) = &m.kind else {
            panic!("不是矩陣乘");
        };
        assert_eq!([x.at(0, 0), x.at(1, 0)], [17, 39]);
        m.set("ffn", 0.0);
        assert_eq!(value(&m, 2), "2,362,368");
        m.set("bias", 0.0);
        assert_eq!(value(&m, 2), "2,359,296");
    }

    #[test]
    fn tap_cells_and_edit() {
        let mut m = new();
        for w in [330.0, 640.0] {
            m.set("n", 2.0);
            let Kind::Matmul(x) = &m.kind else {
                panic!("不是矩陣乘");
            };
            let (pos, cell, h) = x.layout(w);
            assert!(cell >= 40.0 && h <= m.height(0, w));
            assert!(pos
                .iter()
                .all(|p| p.0 >= 0.0 && p.0 + 4.0 * cell <= w + 0.01));
            // 點結果第 3 列第 2 行，再點 B 第 1 列第 2 行
            let tap =
                |p: (f64, f64), i: f64, j: f64| (p.0 + (j + 0.5) * cell, p.1 + (i + 0.5) * cell);
            let (tx, ty) = tap(pos[2], 2.0, 1.0);
            m.tap(0, w, tx, ty);
            assert!(m.parts()[0].lines[0].label.ends_with("第 3 列第 2 行"));
            let (tx, ty) = tap(pos[1], 0.0, 1.0);
            m.tap(0, w, tx, ty);
            m.set("val", -30.0);
            assert!(value(&m, 0).contains("(-9)"), "{}", value(&m, 0));
            m.tap(0, w, -5.0, -5.0);
        }
        // 縮回 2×2 時選取不能掉在外面
        m.set("n", 0.0);
        m.parts();
        m.seen();
    }

    #[test]
    fn biggest_weights_do_not_cover_the_sum() {
        let mut m = new();
        m.set("d_in", 4096.0);
        m.set("d_out", 4096.0);
        for w in [330.0, 800.0] {
            let p = m.prims(2, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
            let bar = p
                .iter()
                .filter_map(|p| match p {
                    Prim::Rect { y, h, .. } => Some(y + h),
                    _ => None,
                })
                .fold(0.0, f64::max);
            let sum = p.iter().find_map(|p| match p {
                Prim::Text { text, y, .. } if text.contains(" + ") => Some(*y),
                _ => None,
            });
            // 字高 13：中線上下各算 8
            assert!(sum.unwrap() - 8.0 > bar, "{sum:?} {bar}");
        }
    }

    #[test]
    fn shapes_say_why() {
        let mut m = new();
        assert_eq!(m.parts()[1].lines[0].tone, Tone::Good);
        assert_eq!(value(&m, 1), "(2×3)(3×4) → 2×4");
        m.set("k2", 9.0);
        assert_eq!(value(&m, 1), "k 不一樣：3 ≠ 4");
        assert_eq!(m.parts()[1].lines[0].tone, Tone::Bad);
    }

    #[test]
    fn keeps_state_and_draws() {
        let mut m = new();
        for (key, v) in [
            ("n", 2.0),
            ("val", 7.0),
            ("m", 4.0),
            ("d_in", 1000.0),
            ("bias", 0.0),
        ] {
            m.set(key, v);
        }
        let mut n = new();
        n.load(&m.save());
        assert_eq!(n.save(), m.save());
        n.load(&json!({"a": 3, "n": "x", "edit": [9], "bias": 1}));
        assert!(n.parts().len() == 3);
        for w in [330.0, 800.0] {
            for part in 0..3 {
                assert!(m.height(part, w) > 0.0);
                let p = m.prims(part, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                let all = format!("{p:?}");
                assert!(!p.is_empty() && !all.contains("NaN") && !all.contains("inf"));
            }
        }
    }
}
