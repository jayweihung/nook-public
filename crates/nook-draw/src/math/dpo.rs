//! 從「哪個比較好」學（dpo-1）：四個 log 機率算 loss、β 讓曲線變陡、訓練時偏好差和通過率兩條線。
//! `params.curve`：`[[第幾步, 偏好差, 通過率 0–1],…]`，步數由小到大；沒給畫示範資料，圖上寫明。
use super::*;

const BARS_H: f64 = 226.0;
const CURVE_H: f64 = 200.0;
const TRAIN_H: f64 = 222.0;
const PAD: f64 = 14.0;
const LO: f64 = -20.0;
/// 長條的 0 在哪、20 個單位畫多長
const ZERO_Y: f64 = 40.0;
const SPAN: f64 = 150.0;
/// 曲線圖的橫軸是偏好差 ±10、縱軸 0–5
const DIFF: f64 = 10.0;
const TOP: f64 = 5.0;
const PLOT_H: f64 = 140.0;
const MAX_POINTS: usize = 500;
const KEYS: [&str; 4] = ["pc", "pr", "rc", "rr"];
const NAMES: [&str; 4] = ["好・自己", "壞・自己", "好・參考", "壞・參考"];
const DEMO: &str = "示範資料，不是實測";

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Dpo {
    /// 好（自己）、壞（自己）、好（參考）、壞（參考）
    logp: [f64; 4],
    beta: f64,
    curve: Vec<(f64, f64, f64)>,
    demo: bool,
    at: usize,
    held: Option<usize>,
}

fn loss(beta: f64, diff: f64) -> f64 {
    // ln(1+e^x)，x 很大時就是 x
    let x = -beta * diff;
    if x > 30.0 {
        x
    } else {
        x.exp().ln_1p()
    }
}

fn demo() -> Vec<(f64, f64, f64)> {
    let diff = [0.0, 0.8, 1.7, 2.6, 3.5, 4.3, 5.1, 5.8, 6.4, 7.0, 7.5];
    let rate = [62, 68, 73, 76, 77, 77, 76, 74, 73, 71, 70];
    (0..diff.len())
        .map(|i| (i as f64 * 20.0, diff[i], f64::from(rate[i]) / 100.0))
        .collect()
}

impl Dpo {
    pub(super) fn new(params: &Value) -> Option<Dpo> {
        let (curve, demo) = match &params["curve"] {
            Value::Null => (demo(), true),
            v => {
                let rows: Vec<(f64, f64, f64)> = serde_json::from_value(v.clone()).ok()?;
                let ok = (2..=MAX_POINTS).contains(&rows.len())
                    && rows.iter().all(|r| {
                        (0.0..=1e9).contains(&r.0) && r.1.abs() <= 1e6 && (0.0..=1.0).contains(&r.2)
                    })
                    && rows.windows(2).all(|p| p[0].0 < p[1].0);
                if !ok {
                    return None;
                }
                (rows, false)
            }
        };
        Some(Dpo {
            // 開場不停在課文要猜的那幾組數字上
            logp: [-9.0, -13.0, -12.0, -12.5],
            beta: 0.2,
            curve,
            demo,
            at: 0,
            held: None,
        })
    }

    fn diff(&self) -> f64 {
        let [pc, pr, rc, rr] = self.logp;
        (pc - pr) - (rc - rr)
    }

    fn col(w: f64) -> f64 {
        (w - 2.0 * PAD) / 4.0
    }

    fn bar_y(v: f64) -> f64 {
        ZERO_Y + v / LO * SPAN
    }

    fn draw_bars(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let col = Self::col(w);
        for (i, &v) in self.logp.iter().enumerate() {
            let x = PAD + (i as f64 + 0.5) * col;
            let color = if i % 2 == 0 { c.c.accent } else { c.z };
            text(out, NAMES[i], x, 14.0, c.c.fg, TextAlign::Center);
            let y = Self::bar_y(v);
            // 參考模型的兩條畫成框，跟自己的分開
            if i < 2 {
                fill(out, x - 12.0, ZERO_Y, 24.0, y - ZERO_Y, color);
            } else {
                frame_w(out, x - 12.0, ZERO_Y, 24.0, y - ZERO_Y, color, 2.0);
            }
            dot_at(out, x, y, 8.0, c.c.fg);
            text(out, num(v, 1), x + 16.0, y, c.c.fg, TextAlign::Left);
        }
        segment(out, (PAD, ZERO_Y), (w - PAD, ZERO_Y), c.c.muted, 1.0, false);
        let said = format!("loss = {:.4}", loss(self.beta, self.diff()));
        text(out, said, w / 2.0, 214.0, c.c.fg, TextAlign::Center);
    }

    fn draw_curve(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let (left, top) = (34.0, 24.0);
        let x = |d: f64| left + (d.clamp(-DIFF, DIFF) + DIFF) / (2.0 * DIFF) * (w - left - PAD);
        let y = |l: f64| top + PLOT_H - l.min(TOP) / TOP * PLOT_H;
        let said = format!("β = {} 的 loss（淡線是 β = 0.1）", num(self.beta, 2));
        text(out, said, 2.0, 12.0, c.c.fg, TextAlign::Left);
        frame(out, left, top, w - left - PAD, PLOT_H, c.c.line);
        segment(
            out,
            (x(0.0), top),
            (x(0.0), top + PLOT_H),
            c.c.line,
            1.0,
            true,
        );
        for (beta, color, width) in [(0.1, c.c.muted, 1.0), (self.beta, c.c.accent, 2.5)] {
            let mut last = None;
            for k in 0..=60 {
                let d = -DIFF + k as f64 / 60.0 * 2.0 * DIFF;
                let now = (x(d), y(loss(beta, d)));
                if let Some(before) = last {
                    segment(out, before, now, color, width, false);
                }
                last = Some(now);
            }
        }
        let d = self.diff();
        dot_at(out, x(d), y(loss(self.beta, d)), 6.0, c.c.fg);
        for v in [0.0, TOP] {
            text(
                out,
                num(v, 0),
                left - 4.0,
                y(v),
                c.c.muted,
                TextAlign::Right,
            );
        }
        for v in [-DIFF, 0.0, DIFF] {
            text(
                out,
                num(v, 0),
                x(v),
                top + PLOT_H + 14.0,
                c.c.muted,
                TextAlign::Center,
            );
        }
        let said = "偏好差（超出範圍的畫在邊上）";
        text(out, said, w / 2.0, 194.0, c.c.muted, TextAlign::Center);
    }

    /// 訓練圖的橫座標
    fn step_x(&self, w: f64, i: usize) -> f64 {
        let (first, last) = (self.curve[0].0, self.curve[self.curve.len() - 1].0);
        PAD + (self.curve[i].0 - first) / (last - first) * (w - 2.0 * PAD)
    }

    fn draw_train(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let lo = self.curve.iter().fold(0.0_f64, |m, r| m.min(r.1));
        let hi = self.curve.iter().fold(1.0_f64, |m, r| m.max(r.1));
        let (_, diff, rate) = self.curve[self.at];
        let rows = [
            (format!("偏好差 {}", num(diff, 2)), c.c.accent, 6.0),
            (format!("通過率 {}%", num(rate * 100.0, 1)), c.z, 106.0),
        ];
        for (n, (said, color, top)) in rows.into_iter().enumerate() {
            text(out, said, PAD, top + 8.0, color, TextAlign::Left);
            let y = |r: &(f64, f64, f64)| {
                let share = if n == 0 { (r.1 - lo) / (hi - lo) } else { r.2 };
                top + 86.0 - share * 66.0
            };
            frame(out, PAD, top + 18.0, w - 2.0 * PAD, 70.0, c.c.line);
            for i in 1..self.curve.len() {
                let from = (self.step_x(w, i - 1), y(&self.curve[i - 1]));
                let to = (self.step_x(w, i), y(&self.curve[i]));
                segment(out, from, to, color, 2.0, false);
            }
            let x = self.step_x(w, self.at);
            dot_at(out, x, y(&self.curve[self.at]), 5.0, c.c.fg);
        }
        let x = self.step_x(w, self.at);
        segment(out, (x, 24.0), (x, 194.0), c.c.fg, 1.0, true);
        let said = format!("第 {} 步", num(self.curve[self.at].0, 0));
        let mid = x.clamp(40.0, w - 40.0);
        text(out, said, mid, 204.0, c.c.fg, TextAlign::Center);
        if self.demo {
            text(out, DEMO, w - PAD, 14.0, c.c.muted, TextAlign::Right);
        }
    }

    fn seek(&mut self, w: f64, x: f64) {
        self.at = (0..self.curve.len())
            .min_by(|&a, &b| {
                (self.step_x(w, a) - x)
                    .abs()
                    .total_cmp(&(self.step_x(w, b) - x).abs())
            })
            .unwrap_or(0);
    }

    /// 通過率比第 0 個點多幾分、偏好差多多少
    fn since_start(&self) -> String {
        let (first, now) = (self.curve[0], self.curve[self.at]);
        let signed = |v: f64, d: usize| {
            let said = num(v, d);
            if v > 0.0 {
                format!("+{said}")
            } else {
                said
            }
        };
        format!(
            "偏好差 {}、通過率 {} 分",
            signed(now.1 - first.1, 2),
            signed((now.2 - first.2) * 100.0, 1)
        )
    }
}

impl Panel for Dpo {
    fn parts(&self) -> Vec<Part> {
        let slide =
            |key: &str, label: &str, lo: f64, hi: f64, step: f64, v: f64, t: String| Knob::Slide {
                key: key.into(),
                label: label.into(),
                lo,
                hi,
                step,
                v,
                text: t,
            };
        let bars = (0..4)
            .map(|i| {
                let v = self.logp[i];
                slide(KEYS[i], NAMES[i], LO, 0.0, 0.5, v, num(v, 1))
            })
            .collect();
        let d = self.diff();
        let now = self.curve[self.at];
        let mut third = vec![
            line(
                "這一步",
                format!(
                    "偏好差 {}、通過率 {}%",
                    num(now.1, 2),
                    num(now.2 * 100.0, 1)
                ),
                Tone::Plain,
            ),
            line("跟開頭比", self.since_start(), Tone::Plain),
        ];
        if self.demo {
            third.push(line("資料", DEMO, Tone::Plain));
        }
        vec![
            Part {
                knobs: bars,
                lines: vec![
                    line("偏好差", num(d, 2), Tone::Plain),
                    line("loss", format!("{:.4}", loss(self.beta, d)), Tone::Plain),
                ],
            },
            Part {
                knobs: vec![slide(
                    "beta",
                    "β",
                    0.01,
                    2.0,
                    0.01,
                    self.beta,
                    num(self.beta, 2),
                )],
                lines: vec![line(
                    "loss",
                    format!("{:.4}", loss(self.beta, d)),
                    Tone::Plain,
                )],
            },
            Part {
                knobs: vec![slide(
                    "at",
                    "第幾步",
                    0.0,
                    (self.curve.len() - 1) as f64,
                    1.0,
                    self.at as f64,
                    num(now.0, 0),
                )],
                lines: third,
            },
        ]
    }

    fn height(&self, part: usize, _w: f64) -> f64 {
        match part {
            0 => BARS_H,
            1 => CURVE_H,
            _ => TRAIN_H,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => self.draw_bars(w, c, &mut out),
            1 => self.draw_curve(w, c, &mut out),
            2 => self.draw_train(w, c, &mut out),
            _ => {}
        }
        out
    }

    fn down(&mut self, part: usize, w: f64, x: f64, y: f64) -> bool {
        let col = Self::col(w);
        self.held = match part {
            0 => {
                let ends: Vec<(f64, f64)> = (0..4)
                    .map(|i| (PAD + (i as f64 + 0.5) * col, Self::bar_y(self.logp[i])))
                    .collect();
                near(&ends, x, y)
            }
            2 => {
                self.seek(w, x);
                Some(4)
            }
            _ => None,
        };
        self.held.is_some()
    }

    fn drag(&mut self, part: usize, w: f64, x: f64, y: f64) {
        match (part, self.held) {
            (0, Some(i)) if i < 4 => self.set(KEYS[i], (y - ZERO_Y) / SPAN * LO),
            (2, Some(4)) => self.seek(w, x),
            _ => {}
        }
    }

    fn up(&mut self) {
        self.held = None;
    }

    fn set(&mut self, key: &str, v: f64) {
        if !v.is_finite() {
            return;
        }
        if let Some(i) = KEYS.iter().position(|&k| k == key) {
            self.logp[i] = ((v * 2.0).round() / 2.0).clamp(LO, 0.0);
        } else if key == "beta" {
            self.beta = ((v * 100.0).round() / 100.0).clamp(0.01, 2.0);
        } else if key == "at" {
            self.at = (v.round().max(0.0) as usize).min(self.curve.len() - 1);
        }
    }

    fn save(&self) -> Value {
        let [pc, pr, rc, rr] = self.logp;
        json!({"pc": pc, "pr": pr, "rc": rc, "rr": rr, "beta": self.beta, "at": self.at})
    }

    fn load(&mut self, v: &Value) {
        for key in ["pc", "pr", "rc", "rr", "beta", "at"] {
            if let Some(x) = v[key].as_f64() {
                self.set(key, x);
            }
        }
    }

    fn seen(&self) -> Vec<String> {
        let [pc, pr, rc, rr] = self.logp.map(|v| num(v, 1));
        let d = self.diff();
        let now = self.curve[self.at];
        vec![
            format!(
                "好、壞的 log 機率：自己 {pc}、{pr}，參考 {rc}、{rr}；偏好差 {}，β {}，loss {}",
                num(d, 2),
                num(self.beta, 2),
                format!("{:.4}", loss(self.beta, d))
            ),
            format!(
                "訓練線的游標在第 {} 步：偏好差 {}、通過率 {}%{}",
                num(now.0, 0),
                num(now.1, 2),
                num(now.2 * 100.0, 1),
                if self.demo { "（示範資料）" } else { "" }
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::clean;
    use super::*;

    fn new() -> Math {
        Math::new("dpo", &Value::Null).unwrap()
    }

    fn loss_of(v: [f64; 4]) -> String {
        let mut m = new();
        m.set("beta", 0.1);
        for (k, v) in KEYS.iter().zip(v) {
            m.set(k, v);
        }
        m.parts()[0].lines[1].value.clone()
    }

    #[test]
    fn quiz_numbers() {
        assert_eq!(loss_of([-5.0; 4]), "0.6931");
        assert_eq!(loss_of([-10.0, -12.0, -11.0, -11.5]), "0.6210");
        assert_eq!(loss_of([-12.0, -10.0, -11.5, -11.0]), "0.7710");
        assert_eq!(loss_of([-10.0, -12.0, -11.0, -11.0]), "0.5981");
        // 開場不露答案
        let said = new().seen()[0].clone();
        for answer in ["0.6931", "0.6210", "0.7710", "0.5981"] {
            assert!(!said.contains(answer), "{said}");
        }
    }

    #[test]
    fn drag_bar_and_cursor() {
        let mut m = new();
        clean(&m, 3);
        let col = Dpo::col(400.0);
        assert!(m.down(0, 400.0, PAD + col * 0.5, Dpo::bar_y(-9.0)));
        m.drag(0, 400.0, 0.0, Dpo::bar_y(-4.0));
        m.up();
        assert_eq!(m.save()["pc"], json!(-4.0));
        assert!(m.down(2, 400.0, 1000.0, 50.0));
        m.up();
        assert_eq!(m.save()["at"], json!(10));
        let saved = m.save();
        let mut n = new();
        n.load(&saved);
        assert_eq!(n.save(), saved);
        n.set("pc", -1e9);
        n.set("beta", 1e9);
        n.set("at", 1e9);
        clean(&n, 3);
    }

    #[test]
    fn junk_curve() {
        for curve in [
            json!([]),
            json!([[0, 0, 0.5]]),
            json!([[0, 0, 0.5], [0, 1, 0.5]]),
            json!([[0, 0, 0.5], [1, 1, 1.5]]),
            json!([[0, 0], [1, 1]]),
        ] {
            assert!(Math::new("dpo", &json!({ "curve": curve })).is_none());
        }
        let m = Math::new("dpo", &json!({"curve": [[0, -2, 0.1], [20, 3, 0.4]]})).unwrap();
        assert!(m.parts()[2].lines.iter().all(|l| l.value != DEMO));
    }
}
