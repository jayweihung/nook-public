//! 形狀（math-04）：多頭注意力每一步的方塊、因果遮罩、能不能廣播。
use super::*;

const DIMS: usize = 4;
/// 流水線一步的高
const STEP_H: f64 = 84.0;
/// 方塊左邊留給圖的寬
const PIC_W: f64 = 170.0;
/// 廣播表格子
const CELL: f64 = 44.0;
const NAME_W: f64 = 52.0;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Shape {
    b: usize,
    t: usize,
    d: usize,
    h: usize,
    /// 廣播的兩個形狀；0＝沒有這一維（只會在左邊）
    shapes: [[u32; DIMS]; 2],
    /// 正在改的格子（哪一個形狀, 第幾格）
    edit: (usize, usize),
}

impl Shape {
    pub(super) fn new() -> Shape {
        Shape {
            b: 2,
            t: 5,
            d: 12,
            h: 3,
            shapes: [[2, 3, 5, 5], [0, 0, 2, 5]],
            edit: (1, 2),
        }
    }

    fn d_h(&self) -> Option<usize> {
        self.d.is_multiple_of(self.h).then(|| self.d / self.h)
    }

    fn scores(&self) -> u64 {
        (self.b * self.h * self.t * self.t) as u64
    }

    fn seen_cells(&self) -> usize {
        self.t * (self.t + 1) / 2
    }

    /// 廣播結果；不行 → 從右邊數第幾維和那兩個數
    fn broadcast(&self) -> Result<Vec<u32>, (usize, u32, u32)> {
        let mut out = Vec::new();
        for i in (0..DIMS).rev() {
            let (a, b) = (self.shapes[0][i], self.shapes[1][i]);
            if a == 0 && b == 0 {
                break;
            }
            let (x, y) = (a.max(1), b.max(1));
            if x != y && x != 1 && y != 1 {
                return Err((DIMS - i, x, y));
            }
            out.push(x.max(y));
        }
        out.reverse();
        Ok(out)
    }

    fn broadcast_line(&self) -> Line {
        match self.broadcast() {
            Ok(r) => line("廣播", format!("可以，結果 {}", tuple(&r)), Tone::Good),
            Err((n, x, y)) => line(
                "廣播",
                format!("不行：從右邊數第 {n} 維是 {x} 和 {y}"),
                Tone::Bad,
            ),
        }
    }

    fn shape_of(&self, at: usize) -> Vec<u32> {
        self.shapes[at].iter().copied().filter(|&v| v > 0).collect()
    }

    /// 四步：(名字, 形狀字, 幾列, 幾行, 一組幾行, 疊幾張)
    fn steps(&self) -> [(&'static str, String, usize, usize, usize, usize); 4] {
        let Shape { b, t, d, h, .. } = *self;
        let dh = self.d_h();
        let dh_text = dh.map_or("?".into(), |v| v.to_string());
        let dh = dh.unwrap_or(1);
        [
            ("Q", format!("(B,T,d)＝({b}, {t}, {d})"), t, d, d, b),
            (
                "拆頭",
                format!("(B,T,H,d_h)＝({b}, {t}, {h}, {dh_text})"),
                t,
                d,
                dh,
                b,
            ),
            (
                "轉置",
                format!("(B,H,T,d_h)＝({b}, {h}, {t}, {dh_text})"),
                t,
                dh,
                dh,
                h,
            ),
            (
                "分數",
                format!("(B,H,T,T)＝({b}, {h}, {t}, {t})"),
                t,
                t,
                t,
                h,
            ),
        ]
    }

    fn draw_steps(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let narrow = w < 480.0;
        let text_x = if narrow { 4.0 } else { PIC_W + 12.0 };
        for (i, (name, shape, rows, cols, group, stack)) in self.steps().into_iter().enumerate() {
            let y0 = i as f64 * self.step_h(w);
            let broken = i > 0 && self.d_h().is_none();
            let color = if broken { c.x } else { c.c.accent };
            let title = if broken {
                format!("✕ {name}：{} 不能被 {} 整除", self.d, self.h)
            } else {
                format!("{name}　{shape}")
            };
            text(
                out,
                title,
                text_x,
                y0 + 12.0,
                if broken { c.x } else { c.c.fg },
                TextAlign::Left,
            );
            // 窄的圖放字下面，寬的放左邊
            let top = y0 + if narrow { 24.0 } else { 6.0 };
            if broken {
                continue;
            }
            let layers = stack.min(4);
            let unit = (48.0 / rows as f64)
                .min((PIC_W - 40.0) / cols as f64)
                .min(8.0);
            let (bw, bh) = (cols as f64 * unit, rows as f64 * unit);
            for layer in (0..layers).rev() {
                let (x, y) = (
                    8.0 + layer as f64 * 7.0,
                    top + (layers - 1 - layer) as f64 * 5.0,
                );
                fill(out, x, y, bw, bh, mix(c.c.bg, color, 0.35));
                frame(out, x, y, bw, bh, color);
                if layer == 0 {
                    // 一組一組切開（拆頭看得出有幾個頭）
                    let mut at = group;
                    while at < cols {
                        let gx = x + at as f64 * unit;
                        segment(out, (gx, y), (gx, y + bh), c.c.fg, 1.0, false);
                        at += group;
                    }
                }
            }
            if stack > 1 {
                let x = 8.0 + bw + layers as f64 * 7.0 + 4.0;
                text(
                    out,
                    format!("×{stack}"),
                    x,
                    top + bh / 2.0,
                    c.c.muted,
                    TextAlign::Left,
                );
            }
        }
    }

    fn step_h(&self, w: f64) -> f64 {
        if w < 480.0 {
            STEP_H + 12.0
        } else {
            STEP_H
        }
    }

    fn mask_cell(&self, w: f64) -> f64 {
        ((w - 8.0) / self.t as f64).min(30.0)
    }

    fn draw_mask(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let cell = self.mask_cell(w);
        let x0 = (w - cell * self.t as f64) / 2.0;
        text(
            out,
            "列：現在的字　行：看得到誰",
            w / 2.0,
            10.0,
            c.c.muted,
            TextAlign::Center,
        );
        for i in 0..self.t {
            for j in 0..self.t {
                let (x, y) = (x0 + j as f64 * cell, 24.0 + i as f64 * cell);
                let see = j <= i;
                let color = if see {
                    mix(c.c.bg, c.c.accent, 0.45)
                } else {
                    mix(c.c.bg, c.c.muted, 0.2)
                };
                fill(out, x + 1.0, y + 1.0, cell - 2.0, cell - 2.0, color);
                // 不只靠顏色：能看打勾、遮掉打叉
                let (mark, ink) = if see {
                    ("✓", c.c.fg)
                } else {
                    ("✕", c.c.muted)
                };
                text(
                    out,
                    mark,
                    x + cell / 2.0,
                    y + cell / 2.0,
                    ink,
                    TextAlign::Center,
                );
            }
        }
    }

    fn cell_at(w: f64, row: usize, i: usize) -> (f64, f64) {
        let left = (w - NAME_W - DIMS as f64 * CELL) / 2.0 + NAME_W;
        (left + i as f64 * CELL, 8.0 + row as f64 * (CELL + 10.0))
    }

    fn draw_broadcast(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let result = self.broadcast();
        for (row, name) in ["A", "B", "結果"].into_iter().enumerate() {
            let (x0, y) = Self::cell_at(w, row, 0);
            text(
                out,
                name,
                x0 - 10.0,
                y + CELL / 2.0,
                c.c.muted,
                TextAlign::Right,
            );
            for i in 0..DIMS {
                let (x, y) = Self::cell_at(w, row, i);
                let v = match row {
                    0 | 1 => self.shapes[row][i],
                    _ => match &result {
                        Ok(r) if i + r.len() >= DIMS => r[i + r.len() - DIMS],
                        _ => 0,
                    },
                };
                let bad = row == 2 && result.as_ref().is_err_and(|e| DIMS - i == e.0);
                frame(
                    out,
                    x + 2.0,
                    y + 2.0,
                    CELL - 4.0,
                    CELL - 4.0,
                    if bad { c.x } else { c.c.line },
                );
                if row < 2 && self.edit == (row, i) {
                    frame_w(out, x + 4.0, y + 4.0, CELL - 8.0, CELL - 8.0, c.z, 2.5);
                }
                let (s, ink) = match v {
                    _ if bad => ("✕".to_string(), c.x),
                    0 => ("—".to_string(), c.c.muted),
                    v => (v.to_string(), c.c.fg),
                };
                text(
                    out,
                    s,
                    x + CELL / 2.0,
                    y + CELL / 2.0,
                    ink,
                    TextAlign::Center,
                );
            }
        }
        let l = self.broadcast_line();
        let color = if l.tone == Tone::Good {
            c.c.accent
        } else {
            c.x
        };
        let y = Self::cell_at(w, 3, 0).1 + 10.0;
        text(out, l.value, w / 2.0, y, color, TextAlign::Center);
    }
}

fn tuple(v: &[u32]) -> String {
    let parts: Vec<String> = v.iter().map(u32::to_string).collect();
    format!("({})", parts.join(", "))
}

impl Panel for Shape {
    fn parts(&self) -> Vec<Part> {
        let slide = |key: &str, label: &str, lo: f64, hi: f64, v: usize| Knob::Slide {
            key: key.into(),
            label: label.into(),
            lo,
            hi,
            step: 1.0,
            v: v as f64,
            text: v.to_string(),
        };
        let (row, i) = self.edit;
        let v = self.shapes[row][i];
        let dh = match self.d_h() {
            Some(v) => line("d_h＝d/H", v.to_string(), Tone::Plain),
            None => line(
                "d_h＝d/H",
                format!("{} 不能被 {} 整除", self.d, self.h),
                Tone::Bad,
            ),
        };
        let count = match self.d_h() {
            Some(_) => line("分數個數 B·H·T·T", self.scores().to_string(), Tone::Plain),
            None => line("分數個數 B·H·T·T", "算不下去", Tone::Bad),
        };
        vec![
            Part {
                knobs: vec![
                    slide("B", "B（幾句）", 1.0, 4.0, self.b),
                    slide("T", "T（幾個字）", 2.0, 12.0, self.t),
                    slide("d", "d（每字幾個數）", 4.0, 64.0, self.d),
                    slide("H", "H（幾個頭）", 1.0, 8.0, self.h),
                ],
                lines: vec![dh, count],
            },
            Part {
                knobs: vec![slide("T", "T（幾個字）", 2.0, 12.0, self.t)],
                lines: vec![line(
                    "能看的格子 T(T+1)/2",
                    self.seen_cells().to_string(),
                    Tone::Plain,
                )],
            },
            Part {
                knobs: vec![Knob::Slide {
                    key: "val".into(),
                    label: format!("{} 第 {} 格", ["A", "B"][row], i + 1),
                    lo: 0.0,
                    hi: 9.0,
                    step: 1.0,
                    v: f64::from(v),
                    text: if v == 0 {
                        "沒有".into()
                    } else {
                        v.to_string()
                    },
                }],
                lines: vec![self.broadcast_line()],
            },
        ]
    }

    fn height(&self, part: usize, w: f64) -> f64 {
        match part {
            0 => self.step_h(w) * 4.0,
            1 => 24.0 + self.mask_cell(w) * self.t as f64 + 4.0,
            2 => Self::cell_at(w, 3, 0).1 + 24.0,
            _ => 0.0,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => self.draw_steps(w, c, &mut out),
            1 => self.draw_mask(w, c, &mut out),
            2 => self.draw_broadcast(w, c, &mut out),
            _ => {}
        }
        out
    }

    fn tap(&mut self, part: usize, w: f64, x: f64, y: f64) {
        if part != 2 {
            return;
        }
        for row in 0..2 {
            for i in 0..DIMS {
                let (cx, cy) = Self::cell_at(w, row, i);
                if (cx..cx + CELL).contains(&x) && (cy..cy + CELL).contains(&y) {
                    self.edit = (row, i);
                    return;
                }
            }
        }
    }

    fn set(&mut self, key: &str, v: f64) {
        let n = |lo: usize, hi: usize| (v.round().max(0.0) as usize).clamp(lo, hi);
        match key {
            "B" => self.b = n(1, 4),
            "T" => self.t = n(2, 12),
            "d" => self.d = n(4, 64),
            "H" => self.h = n(1, 8),
            "val" => {
                let (row, i) = self.edit;
                let s = &mut self.shapes[row];
                // 最後一維一定要有
                s[i] = n(usize::from(i == DIMS - 1), 9) as u32;
                // 「沒有」只能連在左邊
                if s[i] == 0 {
                    s[..i].fill(0);
                } else {
                    s[i..].iter_mut().filter(|v| **v == 0).for_each(|v| *v = 1);
                }
            }
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({
            "B": self.b, "T": self.t, "d": self.d, "H": self.h,
            "shapes": self.shapes,
            "edit": [self.edit.0, self.edit.1],
        })
    }

    fn load(&mut self, v: &Value) {
        for key in ["B", "T", "d", "H"] {
            if let Some(x) = v[key].as_f64() {
                self.set(key, x);
            }
        }
        if v["shapes"].is_array() {
            for row in 0..2 {
                for i in 0..DIMS {
                    if let Some(x) = v["shapes"][row][i].as_f64() {
                        self.edit = (row, i);
                        self.set("val", x);
                    }
                }
            }
        }
        if let (Some(r), Some(i)) = (v["edit"][0].as_u64(), v["edit"][1].as_u64()) {
            self.edit = ((r as usize).min(1), (i as usize).min(DIMS - 1));
        }
    }

    fn seen(&self) -> Vec<String> {
        let dh = self.d_h().map_or_else(
            || format!("d={} 不能被 H={} 整除", self.d, self.h),
            |v| format!("d_h={v}，分數 {} 個", self.scores()),
        );
        vec![
            format!("B={} T={} d={} H={}：{dh}", self.b, self.t, self.d, self.h),
            format!("因果遮罩 T={}：能看 {} 格", self.t, self.seen_cells()),
            format!(
                "A={} 和 B={}：{}",
                tuple(&self.shape_of(0)),
                tuple(&self.shape_of(1)),
                self.broadcast_line().value
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    fn new() -> Math {
        Math::new("shape", &Value::Null).unwrap()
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
        assert_eq!(values(&m, 0), ["4", "150"]);
        assert_eq!(values(&m, 1), ["15"]);
        assert_eq!(values(&m, 2), ["不行：從右邊數第 2 維是 5 和 2"]);
        // B 改成 (5, 5)
        m.set("val", 5.0);
        assert_eq!(values(&m, 2), ["可以，結果 (2, 3, 5, 5)"]);
        m.set("H", 5.0);
        assert_eq!(values(&m, 0), ["12 不能被 5 整除", "算不下去"]);
    }

    #[test]
    fn missing_dims_stay_on_the_left() {
        let mut m = new();
        // 改 B 第 1 格：中間補 1
        m.tap(
            2,
            330.0,
            Shape::cell_at(330.0, 1, 0).0 + 1.0,
            Shape::cell_at(330.0, 1, 0).1 + 1.0,
        );
        m.set("val", 3.0);
        assert!(m.seen()[2].contains("B=(3, 1, 2, 5)"), "{}", m.seen()[2]);
        m.set("val", 0.0);
        assert!(m.seen()[2].contains("B=(1, 2, 5)"));
        m.tap(
            2,
            330.0,
            Shape::cell_at(330.0, 1, 3).0 + 1.0,
            Shape::cell_at(330.0, 1, 3).1 + 1.0,
        );
        m.set("val", 0.0);
        assert!(m.seen()[2].contains("B=(1, 2, 1)"));
    }

    #[test]
    fn keeps_state_and_draws() {
        let mut m = new();
        for (key, v) in [
            ("B", 4.0),
            ("T", 12.0),
            ("d", 64.0),
            ("H", 8.0),
            ("val", 7.0),
        ] {
            m.set(key, v);
        }
        let mut n = new();
        n.load(&m.save());
        assert_eq!(n.save(), m.save());
        n.load(&json!({"shapes": [[1]], "edit": [99, 99], "T": "x"}));
        n.parts();
        for h in [8.0, 7.0] {
            m.set("H", h);
            for w in [330.0, 800.0] {
                for part in 0..3 {
                    let p = m.prims(part, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                    let all = format!("{p:?}");
                    assert!(!p.is_empty() && !all.contains("NaN") && !all.contains("inf"));
                }
            }
        }
    }
}
