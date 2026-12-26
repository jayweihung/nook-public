//! 梯度下降（math-11）：等高線上走 50 步、一維的球看三種學習率、谷越扁要走越多步。
use super::deriv::Axes;
use super::grad::Surface;
use super::*;

const PICKS: [(Surface, &str); 3] = [
    (Surface::Valley(10.0), "狹長谷 x²+10y²"),
    (Surface::Bowl, "圓碗 x²+y²"),
    (Surface::Bent, "彎谷 (1−x)²+5(y−x²)²"),
];
const STEPS: usize = 50;
/// 平面四邊到 ±REACH：課裡學習率 0.11 是「第 8 步 |y| 超過 4」
const REACH: f64 = 4.0;
/// 一維那段的三個學習率
const ETAS: [f64; 3] = [0.1, 0.9, 1.1];
/// 一維的球畫幾步
const BALL_STEPS: usize = 10;
/// 學習率的指數範圍
const LR_LO: f64 = -3.0;
const LR_HI: f64 = 0.0;
const FLAT: f64 = 100.0;
/// |x| 小於這個算走到底
const DONE: f64 = 0.01;
const FAR: usize = 10_000;
/// 第三段固定的起點
const FLAT_START: [f64; 2] = [1.0, 1.0];
const LOSS_H: f64 = 130.0;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Descent {
    f: usize,
    start: [f64; 2],
    lr: f64,
    flat: f64,
    eta: usize,
    /// 按過「走 50 步」了
    go: bool,
    grab: bool,
}

/// 走過的點；衝出框外就停在框邊，回第幾步
fn walk(s: Surface, start: [f64; 2], lr: f64, steps: usize) -> (Vec<[f64; 2]>, Option<usize>) {
    let mut path = vec![start];
    let mut p = start;
    for k in 1..=steps {
        let g = s.grad(p);
        let next = [p[0] - lr * g[0], p[1] - lr * g[1]];
        if next.iter().all(|v| v.abs() <= REACH) {
            p = next;
            path.push(p);
            continue;
        }
        // 這一步跟框邊的交點
        let t = (0..2)
            .filter(|&i| next[i].abs() > REACH)
            .map(|i| (REACH.copysign(next[i]) - p[i]) / (next[i] - p[i]))
            .fold(1.0, f64::min);
        if t.is_finite() {
            path.push([p[0] + (next[0] - p[0]) * t, p[1] + (next[1] - p[1]) * t]);
        }
        return (path, Some(k));
    }
    (path, None)
}

/// 學習率上限的一半走到底要幾步
fn steps_needed(flat: f64) -> Option<usize> {
    let s = Surface::Valley(flat);
    let lr = 0.5 / flat.max(1.0);
    let mut p = FLAT_START;
    for k in 0..=FAR {
        if p[0].abs() < DONE {
            return Some(k);
        }
        let g = s.grad(p);
        p = [p[0] - lr * g[0], p[1] - lr * g[1]];
    }
    None
}

fn plot_h(w: f64) -> f64 {
    w.min(360.0)
}

fn plane(w: f64) -> Plane {
    Plane::new(w, plot_h(w), REACH)
}

fn draw_path(p: &Plane, path: &[[f64; 2]], color: u32, out: &mut Vec<Prim>) {
    let pts: Vec<(f64, f64)> = path.iter().map(|&q| p.at(q)).collect();
    for pair in pts.windows(2) {
        segment(out, pair[0], pair[1], color, 2.0, false);
    }
    for &(x, y) in &pts {
        dot_at(out, x, y, 2.5, color);
    }
}

impl Descent {
    pub(super) fn new() -> Descent {
        Descent {
            f: 0,
            start: [3.0, 1.0],
            lr: 0.05,
            flat: 10.0,
            eta: 0,
            go: false,
            grab: false,
        }
    }

    fn surface(&self) -> Surface {
        PICKS[self.f].0
    }

    fn walked(&self) -> (Vec<[f64; 2]>, Option<usize>) {
        walk(self.surface(), self.start, self.lr, STEPS)
    }

    fn result(&self) -> (String, Tone) {
        if !self.go {
            return ("按「走 50 步」".into(), Tone::Plain);
        }
        let (path, out) = self.walked();
        match out {
            Some(k) => {
                // 二次曲面出得了框就是越走越遠；彎谷出框後可能走得回來，不說發散
                let why = match self.surface() {
                    Surface::Bent => "",
                    _ => "（發散）",
                };
                (format!("第 {k} 步衝出框外{why}"), Tone::Bad)
            }
            None => {
                let end = path[path.len() - 1];
                let loss = self.surface().f(end);
                let tone = if loss < 0.01 { Tone::Good } else { Tone::Plain };
                let at = format!("({}, {})", num(end[0], 3), num(end[1], 3));
                (format!("走到 {at}，loss {}", num(loss, 4)), tone)
            }
        }
    }

    fn limit(&self) -> String {
        match self.surface() {
            Surface::Valley(a) => num(1.0 / a.max(1.0), 3),
            Surface::Bowl => "1".into(),
            _ => "曲率到處不一樣".into(),
        }
    }

    /// x² 上的球：x 每步乘 (1−2η)
    fn ball(&self) -> Vec<f64> {
        let k = 1.0 - 2.0 * ETAS[self.eta];
        (0..=BALL_STEPS as i32).map(|i| k.powi(i)).collect()
    }

    fn ball_kind(&self) -> (String, Tone) {
        let k = 1.0 - 2.0 * ETAS[self.eta];
        if k.abs() > 1.0 {
            let n = self.ball().iter().position(|x| x.abs() > REACH);
            let n = n.map_or_else(String::new, |n| format!("，第 {n} 步衝出框外"));
            (format!("發散{n}"), Tone::Bad)
        } else if k < 0.0 {
            ("左右來回，但越來越近".into(), Tone::Plain)
        } else {
            ("平穩往下".into(), Tone::Good)
        }
    }

    fn steps_text(&self) -> String {
        steps_needed(self.flat).map_or(format!("超過 {FAR} 步"), |n| format!("{n} 步"))
    }

    fn draw_walk(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let p = plane(w);
        self.surface().draw(&p, None, c, out);
        let (path, gone) = if self.go {
            self.walked()
        } else {
            (vec![self.start], None)
        };
        draw_path(&p, &path, c.z, out);
        let at = p.at(self.start);
        dot_at(out, at.0, at.1, 6.0, c.c.fg);
        let h = plot_h(w);
        let losses: Vec<f64> = path.iter().map(|&q| self.surface().f(q)).collect();
        let max = losses.iter().copied().fold(0.0f64, f64::max).max(DONE);
        let mut a = Axes::new(w, LOSS_H, (0.0, STEPS as f64), (0.0, max));
        a.top = h + 20.0;
        text(
            out,
            "loss（每一步）",
            a.left,
            h + 9.0,
            c.c.muted,
            TextAlign::Left,
        );
        frame(out, a.left, a.top, a.w, a.h, c.c.line);
        let digits = if max < 10.0 { 2 } else { 0 };
        text(
            out,
            num(max, digits),
            a.left - 4.0,
            a.top + 6.0,
            c.c.muted,
            TextAlign::Right,
        );
        let below = a.top + a.h + 10.0;
        text(out, "0", a.left, below, c.c.muted, TextAlign::Center);
        let end = a.left + a.w;
        text(out, "50 步", end, below, c.c.muted, TextAlign::Right);
        if self.go {
            let pts: Vec<(f64, f64)> = losses
                .iter()
                .enumerate()
                .map(|(i, &l)| (i as f64, l))
                .collect();
            a.path(out, &pts, c.c.accent, 2.0, false);
        }
        if let Some(k) = gone {
            let label = format!("第 {k} 步衝出框外");
            // 放圖的下緣，不蓋到上面的刻度
            fill(out, 0.0, h - 15.0, w, 15.0, c.c.bg);
            text(out, label, w / 2.0, h - 7.0, c.x, TextAlign::Center);
        }
    }

    fn draw_ball(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let h = self.height(1, w);
        let a = Axes::new(w, h, (-REACH, REACH), (-0.5, REACH * REACH));
        let floor = a.at(0.0, 0.0).1;
        segment(
            out,
            (a.left, floor),
            (a.left + a.w, floor),
            c.c.muted,
            1.0,
            false,
        );
        for x in [-REACH, 0.0, REACH] {
            let px = a.at(x, 0.0).0;
            text(
                out,
                num(x, 0),
                px,
                floor + 14.0,
                c.c.muted,
                TextAlign::Center,
            );
        }
        let curve: Vec<(f64, f64)> = (-60..=60)
            .map(|i| {
                let x = f64::from(i) / 20.0;
                (x, x * x)
            })
            .collect();
        a.path(out, &curve, c.c.accent, 2.5, false);
        let pts: Vec<(f64, f64)> = self
            .ball()
            .into_iter()
            .take_while(|x| x.abs() <= REACH)
            .map(|x| a.at(x, x * x))
            .collect();
        for pair in pts.windows(2) {
            segment(out, pair[0], pair[1], c.z, 1.5, false);
        }
        // 越後面的點越小；標三個步號，會跟標過的疊在一起就跳到下一步
        let mut marked: Vec<(f64, f64)> = Vec::new();
        for (i, &(x, y)) in pts.iter().enumerate() {
            let r = (7.0 - i as f64 * 0.5).max(2.5);
            dot_at(out, x, y, r, if i == 0 { c.c.fg } else { c.z });
            let free = marked
                .iter()
                .all(|m| (m.0 - x).abs() >= 12.0 || (m.1 - y).abs() >= 14.0);
            if marked.len() < 3 && free {
                marked.push((x, y));
                text(out, i.to_string(), x, y - 15.0, c.c.fg, TextAlign::Center);
            }
        }
        let (kind, tone) = self.ball_kind();
        let color = if tone == Tone::Bad { c.x } else { c.c.fg };
        text(out, kind, w / 2.0, 10.0, color, TextAlign::Center);
    }

    fn draw_flat(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let p = plane(w);
        let s = Surface::Valley(self.flat);
        s.draw(&p, None, c, out);
        let (path, _) = walk(s, FLAT_START, 0.5 / self.flat.max(1.0), 500);
        draw_path(&p, &path, c.z, out);
        let at = p.at(FLAT_START);
        dot_at(out, at.0, at.1, 6.0, c.c.fg);
        let h = plot_h(w);
        let label = format!(
            "上限 {}　走到底 {}",
            num(1.0 / self.flat.max(1.0), 3),
            self.steps_text()
        );
        fill(out, 0.0, h - 15.0, w, 15.0, c.c.bg);
        text(out, label, 8.0, h - 7.0, c.c.fg, TextAlign::Left);
    }
}

impl Panel for Descent {
    fn parts(&self) -> Vec<Part> {
        let start = |key: &str, v: f64| Knob::Slide {
            key: key.into(),
            label: format!("起點 {key}"),
            lo: -REACH,
            hi: REACH,
            step: 0.1,
            v,
            text: num(v, 1),
        };
        let (result, tone) = self.result();
        let ball = self.ball();
        let (kind, ball_tone) = self.ball_kind();
        vec![
            Part {
                knobs: vec![
                    Knob::Pick {
                        key: "f".into(),
                        label: "曲面".into(),
                        options: PICKS.iter().map(|p| p.1.to_string()).collect(),
                        at: self.f,
                    },
                    start("x", self.start[0]),
                    start("y", self.start[1]),
                    Knob::Slide {
                        key: "lr".into(),
                        label: "學習率".into(),
                        lo: LR_LO,
                        hi: LR_HI,
                        step: 0.01,
                        v: self.lr.log10(),
                        text: num(self.lr, 3),
                    },
                    Knob::Press {
                        key: "go".into(),
                        label: "走 50 步".into(),
                    },
                ],
                lines: vec![
                    line("結果", result, tone),
                    line("學習率上限 2/λ", self.limit(), Tone::Plain),
                ],
            },
            Part {
                knobs: vec![Knob::Pick {
                    key: "eta".into(),
                    label: "學習率".into(),
                    options: ETAS.iter().map(|e| num(*e, 1)).collect(),
                    at: self.eta,
                }],
                lines: vec![
                    line("走一步後 x", num(ball[1], 2), Tone::Plain),
                    line(
                        "每步 x 乘上",
                        num(1.0 - 2.0 * ETAS[self.eta], 2),
                        Tone::Plain,
                    ),
                    line("結果", kind, ball_tone),
                ],
            },
            Part {
                knobs: vec![Knob::Slide {
                    key: "flat".into(),
                    label: "谷有多扁".into(),
                    lo: 1.0,
                    hi: FLAT,
                    step: 1.0,
                    v: self.flat,
                    text: format!("x²+{}y²", num(self.flat, 0)),
                }],
                lines: vec![
                    line(
                        "學習率上限 2/λ",
                        num(1.0 / self.flat.max(1.0), 3),
                        Tone::Plain,
                    ),
                    line("用上限的一半走到 |x|<0.01", self.steps_text(), Tone::Plain),
                ],
            },
        ]
    }

    fn height(&self, part: usize, w: f64) -> f64 {
        match part {
            0 => plot_h(w) + LOSS_H + 14.0,
            1 => (w * 0.7).min(260.0),
            _ => plot_h(w),
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => self.draw_walk(w, c, &mut out),
            1 => self.draw_ball(w, c, &mut out),
            2 => self.draw_flat(w, c, &mut out),
            _ => {}
        }
        out
    }

    fn tap(&mut self, part: usize, w: f64, x: f64, y: f64) {
        if part == 0 && y <= plot_h(w) {
            let p = plane(w).back(x, y);
            self.start = p.map(|v| (v.clamp(-REACH, REACH) * 10.0).round() / 10.0);
        }
    }

    fn down(&mut self, part: usize, w: f64, x: f64, y: f64) -> bool {
        self.grab = part == 0 && near(&[plane(w).at(self.start)], x, y).is_some();
        self.grab
    }

    fn drag(&mut self, _part: usize, w: f64, x: f64, y: f64) {
        if self.grab {
            // 拖出圖外就停在邊上
            self.tap(0, w, x, y.min(plot_h(w)));
        }
    }

    fn up(&mut self) {
        self.grab = false;
    }

    fn set(&mut self, key: &str, v: f64) {
        let pick = |n: usize| v.round().clamp(0.0, (n - 1) as f64) as usize;
        match key {
            "f" => self.f = pick(PICKS.len()),
            "x" => self.start[0] = v.clamp(-REACH, REACH),
            "y" => self.start[1] = v.clamp(-REACH, REACH),
            // 指數換回學習率，三位小數：撥得出剛好的 0.1
            "lr" => {
                let lr = 10f64.powf(v.clamp(LR_LO, LR_HI));
                self.lr = (lr * 1000.0).round() / 1000.0;
            }
            "flat" => self.flat = v.round().clamp(1.0, FLAT),
            "eta" => self.eta = pick(ETAS.len()),
            "go" => self.go = true,
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({
            "f": self.f, "x": self.start[0], "y": self.start[1], "lr": self.lr,
            "flat": self.flat, "eta": self.eta, "go": self.go,
        })
    }

    fn load(&mut self, v: &Value) {
        for key in ["f", "x", "y", "flat", "eta"] {
            if let Some(x) = v[key].as_f64() {
                self.set(key, x);
            }
        }
        if let Some(lr) = v["lr"].as_f64().filter(|&lr| lr > 0.0) {
            self.set("lr", lr.log10());
        }
        self.go = v["go"].as_bool().unwrap_or(false);
    }

    fn seen(&self) -> Vec<String> {
        vec![
            format!(
                "{}，起點 ({}, {})，學習率 {}：{}",
                PICKS[self.f].1,
                num(self.start[0], 1),
                num(self.start[1], 1),
                num(self.lr, 3),
                self.result().0
            ),
            format!(
                "x² 學習率 {}：{}",
                num(ETAS[self.eta], 1),
                self.ball_kind().0
            ),
            format!(
                "x²+{}y²：上限 {}，走到底 {}",
                num(self.flat, 0),
                num(1.0 / self.flat.max(1.0), 3),
                self.steps_text()
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    fn new() -> Math {
        Math::new("descent", &Value::Null).unwrap()
    }

    fn value(m: &Math, part: usize, i: usize) -> String {
        m.parts()[part].lines[i].value.clone()
    }

    fn draws(m: &Math) {
        for w in [330.0, 800.0] {
            for part in 0..3 {
                let p = m.prims(part, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                let all = format!("{p:?}");
                assert!(!all.contains("NaN") && !all.contains("inf"), "{part}");
            }
        }
    }

    #[test]
    fn quiz_numbers() {
        let m = new();
        assert_eq!(value(&m, 1, 0), "0.8");
        assert_eq!(value(&m, 0, 1), "0.1");
    }

    #[test]
    fn above_the_limit_runs_out_of_the_box() {
        let mut m = new();
        assert_eq!(value(&m, 0, 0), "按「走 50 步」");
        m.set("go", 0.0);
        assert!(value(&m, 0, 0).starts_with("走到 "));
        draws(&m);
        // 0.11 > 0.1
        m.set("lr", 0.11f64.log10());
        assert_eq!(value(&m, 0, 0), "第 8 步衝出框外（發散）");
        assert_eq!(m.parts()[0].lines[0].tone, Tone::Bad);
        m.set("lr", 0.0);
        for f in 0..3 {
            m.set("f", f64::from(f));
            draws(&m);
        }
        m.set("eta", 2.0);
        assert_eq!(value(&m, 1, 2), "發散，第 8 步衝出框外");
        draws(&m);
    }

    #[test]
    fn bent_valley_leaving_the_box_is_not_called_diverging() {
        let mut m = new();
        m.set("f", 2.0);
        m.set("x", 4.0);
        m.set("y", 4.0);
        m.set("lr", 0.003f64.log10());
        m.set("go", 0.0);
        assert_eq!(value(&m, 0, 0), "第 1 步衝出框外");
    }

    #[test]
    fn ball_step_numbers_do_not_overlap() {
        let mut m = new();
        for eta in 0..3 {
            m.set("eta", f64::from(eta));
            for w in [330.0, 800.0] {
                let p = m.prims(1, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                let at: Vec<(f64, f64)> = p
                    .iter()
                    .filter_map(|p| match p {
                        Prim::Text { x, y, .. } => Some((*x, *y)),
                        _ => None,
                    })
                    .collect();
                for (i, a) in at.iter().enumerate() {
                    for b in &at[i + 1..] {
                        let apart = (a.0 - b.0).abs() >= 10.0 || (a.1 - b.1).abs() >= 13.0;
                        assert!(apart, "{eta} {w} {a:?} {b:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn flatter_valley_takes_more_steps() {
        let n: Vec<usize> = [1.0, 10.0, 100.0]
            .iter()
            .map(|&a| steps_needed(a).unwrap())
            .collect();
        // 課文寫的三個數
        assert_eq!(n, [1, 44, 459]);
    }

    #[test]
    fn start_is_tapped_dragged_and_saved() {
        let mut m = new();
        let w = 330.0;
        let (x, y) = plane(w).at([-1.0, 2.0]);
        m.tap(0, w, x, y);
        assert!(m.down(0, w, x + 5.0, y));
        let (x, y) = plane(w).at([9.0, -1.0]);
        m.drag(0, w, x, y);
        m.up();
        assert_eq!(m.save()["x"], 4.0);
        assert_eq!(m.save()["y"], -1.0);
        m.set("go", 0.0);
        let mut n = new();
        n.load(&m.save());
        assert_eq!(n.save(), m.save());
    }
}
