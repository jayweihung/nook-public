//! 對數座標上的直線（math-26）：三個點拖得動，換擬合範圍、要不要先減地板，先看直線猜到哪，
//! 再揭開真的值。資料是示意的。
use super::inference::{index, press, saved};
use super::*;

/// 最右邊畫到哪
const X_MAX: f64 = 384.0;
const HEIGHT: f64 = 240.0;
const LEFT: f64 = 40.0;
const RIGHT: f64 = 14.0;
const TOP: f64 = 30.0;
const BOTTOM: f64 = 26.0;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Loglog {
    a: f64,
    b: f64,
    floor: f64,
    windows: Vec<[f64; 3]>,
    far: Vec<f64>,
    window: usize,
    ys: [f64; 3],
    subtract: bool,
    shown: bool,
    grab: Option<usize>,
}

impl Loglog {
    pub(super) fn new(params: &Value) -> Self {
        let get = |k: &str, d: f64, lo: f64, hi: f64| {
            params[k]
                .as_f64()
                .filter(|v| v.is_finite())
                .unwrap_or(d)
                .clamp(lo, hi)
        };
        let x = |v: &Value| v.as_f64().filter(|x| (1.0..=256.0).contains(x));
        let mut windows: Vec<[f64; 3]> = params["windows"]
            .as_array()
            .into_iter()
            .flatten()
            .take(3)
            .filter_map(|w| Some([x(&w[0])?, x(&w[1])?, x(&w[2])?]))
            .filter(|w| w[0] < w[1] && w[1] < w[2])
            .collect();
        if windows.is_empty() {
            windows = vec![[1.0, 2.0, 4.0], [4.0, 8.0, 16.0]];
        }
        let mut far: Vec<f64> = params["far"]
            .as_array()
            .into_iter()
            .flatten()
            .take(4)
            .filter_map(x)
            .collect();
        if far.is_empty() {
            far = vec![8.0, 32.0, 256.0];
        }
        let mut out = Self {
            a: get("a", 3.0, 0.1, 100.0),
            b: get("b", -0.35, -2.0, -0.05),
            floor: get("floor", 1.0, 0.0, 10.0),
            windows,
            far,
            window: 0,
            ys: [0.0; 3],
            subtract: false,
            shown: false,
            grab: None,
        };
        out.ys = out.xs().map(|x| out.truth(x));
        out
    }

    fn xs(&self) -> [f64; 3] {
        self.windows[self.window]
    }

    fn truth(&self, x: f64) -> f64 {
        self.a * x.powf(self.b) + self.floor
    }

    fn lifted(&self) -> f64 {
        if self.subtract {
            self.floor
        } else {
            0.0
        }
    }

    /// 取對數後的最小平方：回 (a, b)；減地板時擬合的是 y−地板
    fn line(&self) -> (f64, f64) {
        let pts: Vec<(f64, f64)> = (self.xs().into_iter().zip(self.ys))
            .map(|(x, y)| (x.ln(), (y - self.lifted()).max(1e-3).ln()))
            .collect();
        let n = pts.len() as f64;
        let (mx, my) = (
            pts.iter().map(|p| p.0).sum::<f64>() / n,
            pts.iter().map(|p| p.1).sum::<f64>() / n,
        );
        let b = pts.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum::<f64>()
            / pts.iter().map(|p| (p.0 - mx).powi(2)).sum::<f64>();
        ((my - b * mx).exp(), b)
    }

    fn guess(&self, x: f64) -> f64 {
        let (a, b) = self.line();
        a * x.powf(b) + self.lifted()
    }

    /// 縱軸的上下限：固定照真的曲線，拖的時候不跳
    fn range(&self) -> (f64, f64) {
        (self.truth(X_MAX).max(0.01) * 0.7, self.truth(1.0) * 1.8)
    }

    fn x(w: f64, x: f64) -> f64 {
        LEFT + (w - LEFT - RIGHT) * (x / 0.8).ln() / (X_MAX / 0.8).ln()
    }

    fn y(&self, v: f64) -> f64 {
        let (lo, hi) = self.range();
        let t = ((v / lo).ln() / (hi / lo).ln()).clamp(0.0, 1.0);
        HEIGHT - BOTTOM - (HEIGHT - BOTTOM - TOP) * t
    }

    fn value(&self, y: f64) -> f64 {
        let (lo, hi) = self.range();
        let t = ((HEIGHT - BOTTOM - y) / (HEIGHT - BOTTOM - TOP)).clamp(0.0, 1.0);
        lo * (hi / lo).powf(t)
    }

    fn readout(&self) -> Vec<Line> {
        let (a, b) = self.line();
        let plus = if self.subtract {
            format!("＋{}", num(self.floor, 2))
        } else {
            String::new()
        };
        let mut out = vec![line(
            "直線",
            format!("y＝{}·x^{}{plus}", num(a, 3), num(b, 3)),
            Tone::Plain,
        )];
        for &x in &self.far {
            let guess = self.guess(x);
            let (value, tone) = if self.shown {
                let real = self.truth(x);
                let off = (guess - real) / real * 100.0;
                (
                    format!(
                        "猜 {}，真的 {}（差 {}%）",
                        num(guess, 3),
                        num(real, 3),
                        num(off, 1)
                    ),
                    if off.abs() < 5.0 {
                        Tone::Good
                    } else {
                        Tone::Bad
                    },
                )
            } else {
                (format!("猜 {}", num(guess, 3)), Tone::Plain)
            };
            out.push(line(format!("x＝{}", num(x, 0)).as_str(), value, tone));
        }
        out
    }
}

impl Panel for Loglog {
    fn parts(&self) -> Vec<Part> {
        vec![Part {
            knobs: vec![
                Knob::Pick {
                    key: "window".into(),
                    label: "擬合範圍".into(),
                    options: (self.windows.iter())
                        .map(|w| format!("x＝{}–{}", num(w[0], 0), num(w[2], 0)))
                        .collect(),
                    at: self.window,
                },
                Knob::Pick {
                    key: "subtract".into(),
                    label: "先減地板".into(),
                    options: vec!["不減".into(), "減".into()],
                    at: usize::from(self.subtract),
                },
                press("show", "揭開"),
            ],
            lines: self.readout(),
        }]
    }

    fn height(&self, _part: usize, _w: f64) -> f64 {
        HEIGHT
    }

    fn prims(&self, _part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let faint = mix(c.c.bg, c.c.line, 0.7);
        text(
            &mut out,
            "兩軸都是對數；示意資料。點可以上下拖",
            10.0,
            12.0,
            c.c.muted,
            TextAlign::Left,
        );
        for x in (0..9).map(|k| f64::from(1 << k)) {
            let px = Self::x(w, x);
            segment(
                &mut out,
                (px, TOP),
                (px, HEIGHT - BOTTOM),
                faint,
                1.0,
                false,
            );
            text(
                &mut out,
                num(x, 0),
                px,
                HEIGHT - 12.0,
                c.c.muted,
                TextAlign::Center,
            );
        }
        let (lo, hi) = self.range();
        let mut v = 2f64.powf(lo.log2().ceil());
        let xs = self.xs();
        while v <= hi {
            let py = self.y(v);
            segment(&mut out, (LEFT, py), (w - RIGHT, py), faint, 1.0, false);
            text(
                &mut out,
                num(v, 2),
                LEFT - 5.0,
                py,
                c.c.muted,
                TextAlign::Right,
            );
            v *= 2.0;
        }
        // 直線：量過的範圍實線，往外猜的虛線；各一條路徑，虛線的節奏才不會每小段重來
        for (from, to, dash) in [
            (0.8, xs[0], true),
            (xs[0], xs[2], false),
            (xs[2], X_MAX, true),
        ] {
            let mut path: Vec<PathOp> = vec![];
            for i in 0..=60 {
                let x = from * (to / from).powf(f64::from(i) / 60.0);
                let v = self.guess(x);
                if (lo..=hi).contains(&v) {
                    let p = (Self::x(w, x), self.y(v));
                    path.push(if path.is_empty() {
                        PathOp::MoveTo(p.0, p.1)
                    } else {
                        PathOp::LineTo(p.0, p.1)
                    });
                }
            }
            out.push(Prim::Stroke {
                path,
                color: css(c.c.accent),
                width: 2.0,
                dash: if dash { vec![5.0, 4.0] } else { vec![] },
                cap: LineCap::Round,
            });
        }
        for (x, y) in xs.into_iter().zip(self.ys) {
            dot_at(&mut out, Self::x(w, x), self.y(y), 7.0, c.c.fg);
        }
        if self.shown {
            for &x in &self.far {
                let (px, py) = (Self::x(w, x), self.y(self.truth(x)));
                dot_at(&mut out, px, py, 5.0, c.z);
                text(&mut out, "真的", px, py - 14.0, c.z, TextAlign::Center);
            }
        }
        out
    }

    fn down(&mut self, _part: usize, w: f64, x: f64, y: f64) -> bool {
        let pts: Vec<(f64, f64)> = self
            .xs()
            .into_iter()
            .zip(self.ys)
            .map(|(px, py)| (Self::x(w, px), self.y(py)))
            .collect();
        self.grab = near(&pts, x, y);
        self.grab.is_some()
    }

    fn drag(&mut self, _part: usize, _w: f64, _x: f64, y: f64) {
        if let Some(i) = self.grab {
            self.set(["y0", "y1", "y2"][i], self.value(y));
        }
    }

    fn up(&mut self) {
        self.grab = None;
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "window" => {
                let at = index(v, self.windows.len() - 1);
                if at != self.window {
                    self.window = at;
                    self.ys = self.xs().map(|x| self.truth(x));
                    self.shown = false;
                }
            }
            "subtract" => self.subtract = v >= 0.5,
            "show" => self.shown = true,
            "y0" | "y1" | "y2" => {
                let (lo, hi) = self.range();
                let i = usize::from(key.as_bytes()[1] - b'0');
                self.ys[i] = v.clamp(lo, hi);
            }
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"window": self.window, "subtract": self.subtract, "ys": self.ys, "shown": self.shown})
    }

    fn load(&mut self, v: &Value) {
        self.set(
            "window",
            saved(v, "window", 0, self.windows.len() - 1) as f64,
        );
        self.subtract = v["subtract"] == true;
        for (i, key) in ["y0", "y1", "y2"].into_iter().enumerate() {
            if let Some(y) = v["ys"][i].as_f64() {
                self.set(key, y);
            }
        }
        self.shown = v["shown"] == true;
    }

    fn seen(&self) -> Vec<String> {
        let xs = self.xs();
        let mut out = vec![format!(
            "擬合 x＝{}–{}、{}地板",
            num(xs[0], 0),
            num(xs[2], 0),
            if self.subtract { "先減" } else { "不減" }
        )];
        out.extend(
            self.readout()
                .iter()
                .map(|l| format!("{} {}", l.label, l.value)),
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // mutation：沒取對數就擬合、減了地板沒加回去、沒按就露出真的值 → 紅
    #[test]
    fn 定案的數字_減地板就全中() {
        let mut l = Loglog::new(&json!({}));
        let (a, b) = l.line();
        assert_eq!((num(a, 4), num(b, 4)), ("3.9918".into(), "-0.2454".into()));
        assert!(!format!("{:?}", l.readout()).contains("真的"));
        l.set("show", 0.0);
        let r = l.readout();
        assert_eq!(r[1].value, "猜 2.397，真的 2.449（差 -2.1%）");
        assert_eq!(r[3].value, "猜 1.024，真的 1.431（差 -28.4%）");
        l.set("subtract", 1.0);
        assert!(l.readout().iter().all(|x| x.tone != Tone::Bad));
        l.set("window", 1.0);
        assert!(!l.shown && l.xs() == [4.0, 8.0, 16.0]);
        l = Loglog::new(&json!({}));
        let (x, y) = (Loglog::x(330.0, 1.0), l.y(l.ys[0]));
        assert!(l.down(0, 330.0, x + 5.0, y - 5.0));
        l.drag(0, 330.0, x, y + 30.0);
        l.up();
        assert!(l.ys[0] < 4.0);
        let mut m = Math::new("loglog", &json!({})).unwrap();
        super::super::tests::clean(&m, 1);
        m.set("window", 1.0);
        m.set("subtract", 1.0);
        m.set("y1", 0.0);
        m.set("show", 0.0);
        super::super::tests::clean(&m, 1);
        let mut again = Math::new("loglog", &json!({})).unwrap();
        again.load(&m.save());
        assert_eq!(again, m);
    }
}
