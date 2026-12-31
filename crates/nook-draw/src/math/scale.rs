//! 同一筆算力，模型大一點還是資料多一點（scale-1）。只放量到的點（build.params），猜哪一格最高（最低的兩格常常分不出高下），揭開後最高、最低都講。
use super::inference::{index, press, saved, BLANK};
use super::*;

const HEIGHT: f64 = 266.0;
const LEFT: f64 = 48.0;
const TOP: f64 = 30.0;
const BOTTOM: f64 = 60.0;

#[derive(Clone, Debug, PartialEq)]
struct Point {
    params: f64,
    tokens: f64,
    loss: Vec<f64>,
}

impl Point {
    fn mean(&self) -> Option<f64> {
        (!self.loss.is_empty()).then(|| self.loss.iter().sum::<f64>() / self.loss.len() as f64)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Run {
    compute: f64,
    points: Vec<Point>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Scale {
    runs: Vec<Run>,
    run: usize,
    guess: usize,
    shown: bool,
}

/// 50,000,000 → 5,000 萬
fn big(v: f64) -> String {
    for (unit, name) in [(1e8, "億"), (1e4, "萬")] {
        if v >= unit {
            return format!("{} {name}", num(v / unit, 1));
        }
    }
    num(v, 0)
}

impl Scale {
    pub(super) fn new(params: &Value) -> Option<Self> {
        let pos = |v: &Value| v.as_f64().filter(|x| x.is_finite() && *x > 0.0);
        let mut runs = vec![];
        for r in params["runs"].as_array()?.iter().take(2) {
            let mut points: Vec<Point> = r["points"]
                .as_array()?
                .iter()
                .take(8)
                .map(|p| {
                    Some(Point {
                        params: pos(&p["params"])?,
                        tokens: pos(&p["tokens"])?,
                        loss: p["loss"]
                            .as_array()
                            .map(|l| l.iter().filter_map(pos).take(8).collect())
                            .unwrap_or_default(),
                    })
                })
                .collect::<Option<_>>()?;
            points.sort_by(|a, b| a.params.total_cmp(&b.params));
            if !points.is_empty() {
                runs.push(Run {
                    compute: pos(&r["compute"])?,
                    points,
                });
            }
        }
        Some(Self {
            runs,
            run: 0,
            guess: 0,
            shown: false,
        })
    }

    fn now(&self) -> Option<&Run> {
        self.runs.get(self.run)
    }

    /// 猜的那一格：兩筆算力點數可能不同，讀數、標色、圖上都用夾過的這個
    fn picked(&self) -> usize {
        let last = self.now().map_or(0, |r| r.points.len() - 1);
        self.guess.min(last)
    }

    /// 平均 loss 最高（`high`）或最低的那一格
    fn extreme(&self, high: bool) -> Option<usize> {
        let points = &self.now()?.points;
        let means = (0..points.len()).filter_map(|i| Some((i, points[i].mean()?)));
        let by = |a: &(usize, f64), b: &(usize, f64)| a.1.total_cmp(&b.1);
        match high {
            true => means.max_by(by),
            false => means.min_by(by),
        }
        .map(|p| p.0)
    }

    fn readout(&self) -> Vec<Line> {
        let Some(run) = self.now() else {
            return vec![line("量的結果", "未量", Tone::Plain)];
        };
        let p = &run.points[self.picked()];
        let mut out = vec![
            line(
                "你猜最高的",
                format!("{}參數、{} token", big(p.params), big(p.tokens)),
                Tone::Plain,
            ),
            line("量到最高的", BLANK, Tone::Plain),
            line("量到最低的", BLANK, Tone::Plain),
        ];
        if self.shown {
            let said = |i: Option<usize>| {
                i.map_or_else(
                    || "未量".into(),
                    |i| {
                        let q = &run.points[i];
                        let loss = q.mean().unwrap_or_default();
                        format!("{}參數（loss {}）", big(q.params), num(loss, 3))
                    },
                )
            };
            let high = self.extreme(true);
            let tone = match high {
                Some(i) if i == self.picked() => Tone::Good,
                Some(_) => Tone::Bad,
                None => Tone::Plain,
            };
            out[1] = line("量到最高的", said(high), tone);
            out[2] = line("量到最低的", said(self.extreme(false)), Tone::Plain);
        }
        out
    }
}

impl Panel for Scale {
    fn parts(&self) -> Vec<Part> {
        let mut knobs = vec![];
        if self.runs.len() > 1 {
            knobs.push(Knob::Pick {
                key: "run".into(),
                label: "算力".into(),
                options: (self.runs.iter().enumerate())
                    .map(|(i, _)| ["基本", "更大"][i].to_string())
                    .collect(),
                at: self.run,
            });
        }
        if let Some(run) = self.now() {
            knobs.push(Knob::Pick {
                key: "guess".into(),
                label: "猜哪個最高".into(),
                options: run.points.iter().map(|p| big(p.params)).collect(),
                at: self.picked(),
            });
            knobs.push(press("show", "看測量"));
        }
        vec![Part {
            knobs,
            lines: self.readout(),
        }]
    }

    fn height(&self, _part: usize, _w: f64) -> f64 {
        HEIGHT
    }

    fn prims(&self, _part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let Some(run) = self.now() else {
            return super::inference::message(w, HEIGHT, c, "未量");
        };
        text(
            &mut out,
            format!("算力固定 {:.1e}＝6×參數×token", run.compute),
            10.0,
            12.0,
            c.c.muted,
            TextAlign::Left,
        );
        let n = run.points.len();
        let slot = (w - LEFT - 10.0) / n as f64;
        let at = |i: usize| LEFT + slot * (i as f64 + 0.5);
        let base = HEIGHT - BOTTOM;
        segment(
            &mut out,
            (LEFT, base),
            (w - 10.0, base),
            c.c.line,
            1.0,
            false,
        );
        for (i, p) in run.points.iter().enumerate() {
            let color = if i == self.picked() {
                c.c.fg
            } else {
                c.c.muted
            };
            text(
                &mut out,
                big(p.params),
                at(i),
                base + 14.0,
                color,
                TextAlign::Center,
            );
            text(
                &mut out,
                big(p.tokens),
                at(i),
                base + 30.0,
                c.c.muted,
                TextAlign::Center,
            );
        }
        text(
            &mut out,
            "參數",
            6.0,
            base + 14.0,
            c.c.muted,
            TextAlign::Left,
        );
        text(
            &mut out,
            "資料",
            6.0,
            base + 30.0,
            c.c.muted,
            TextAlign::Left,
        );
        for (i, p) in run.points.iter().enumerate() {
            let ratio = p.tokens / p.params;
            let each = num(ratio, if ratio < 1.0 { 3 } else { 1 });
            text(
                &mut out,
                each,
                at(i),
                base + 46.0,
                c.c.muted,
                TextAlign::Center,
            );
        }
        text(
            &mut out,
            "每參數",
            2.0,
            base + 46.0,
            c.c.muted,
            TextAlign::Left,
        );
        if !self.shown {
            text(
                &mut out,
                "模型越大，同樣算力能餵的資料越少。",
                w / 2.0,
                HEIGHT / 2.0 - 24.0,
                c.c.muted,
                TextAlign::Center,
            );
            text(
                &mut out,
                "先猜哪個大小 loss 最高",
                w / 2.0,
                HEIGHT / 2.0,
                c.c.fg,
                TextAlign::Center,
            );
            return out;
        }
        // 兩個算力用同一把尺，換了看得出最低點移到哪
        let all = self
            .runs
            .iter()
            .flat_map(|r| &r.points)
            .flat_map(|p| &p.loss);
        let (lo, hi) = all.fold((f64::MAX, f64::MIN), |(a, b), &v| (a.min(v), b.max(v)));
        let pad = ((hi - lo) * 0.1).max(0.01);
        let y = |v: f64| {
            base - 12.0 - (base - 12.0 - TOP - 8.0) * (v - lo + pad) / (hi - lo + 2.0 * pad)
        };
        if lo <= hi {
            for v in [lo, hi] {
                text(
                    &mut out,
                    num(v, 2),
                    LEFT - 4.0,
                    y(v),
                    c.c.muted,
                    TextAlign::Right,
                );
            }
        }
        let best = self.extreme(false);
        let mut last: Option<(f64, f64)> = None;
        for (i, p) in run.points.iter().enumerate() {
            let Some(mean) = p.mean() else {
                text(
                    &mut out,
                    "未量",
                    at(i),
                    base - 20.0,
                    c.c.muted,
                    TextAlign::Center,
                );
                last = None;
                continue;
            };
            let here = (at(i), y(mean));
            if let Some(from) = last {
                // 虛線：兩格中間沒量
                segment(&mut out, from, here, c.c.accent, 2.0, true);
            }
            last = Some(here);
            for &v in &p.loss {
                dot_at(&mut out, at(i) + 6.0, y(v), 3.0, c.c.muted);
            }
            let is_best = Some(i) == best;
            dot_at(
                &mut out,
                here.0,
                here.1,
                if is_best { 7.0 } else { 4.5 },
                if is_best { c.z } else { c.c.accent },
            );
        }
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "run" => self.run = index(v, self.runs.len().saturating_sub(1)),
            "guess" => self.guess = index(v, 7),
            "show" => self.shown = true,
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"run": self.run, "guess": self.guess, "shown": self.shown})
    }

    fn load(&mut self, v: &Value) {
        self.run = saved(v, "run", 0, self.runs.len().saturating_sub(1));
        self.guess = saved(v, "guess", 0, 7);
        self.shown = v["shown"] == true;
    }

    fn seen(&self) -> Vec<String> {
        self.readout()
            .iter()
            .filter(|l| l.value != BLANK)
            .map(|l| format!("{} {}", l.label, l.value))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // mutation：沒猜就畫出 loss、最低點挑單顆種子、沒量的當 0 → 紅
    #[test]
    fn 先猜才看得到_沒量的寫未量() {
        let params = json!({"runs": [{"compute": 1.2e15, "points": [
            {"params": 1e6, "tokens": 2e8, "loss": [2.0, 2.2]},
            {"params": 4e6, "tokens": 5e7, "loss": [1.9, 1.9]},
            {"params": 1.6e7, "tokens": 1.25e7, "loss": []}]}]});
        let mut m = Math::new("scale", &params).unwrap();
        let shown = |m: &Math| format!("{:?}{:?}", m.seen(), m.parts()[0].lines);
        assert!(!shown(&m).contains("1.9"));
        let prims = |m: &Math| {
            format!(
                "{:?}",
                m.prims(
                    0,
                    330.0,
                    &crate::chip_theme::WAVE,
                    &qt_chart::render::text::FixedWidthMeasurer
                )
            )
        };
        assert!(!prims(&m).contains("1.9") && !prims(&m).contains("2.2"));
        super::super::tests::clean(&m, 1);
        m.set("show", 0.0);
        assert!(shown(&m).contains("400 萬參數（loss 1.9）"));
        assert!(shown(&m).contains("100 萬參數（loss 2.1）"));
        assert!(prims(&m).contains("未量"));
        super::super::tests::clean(&m, 1);
        let mut again = Math::new("scale", &params).unwrap();
        again.load(&m.save());
        assert_eq!(again, m);
        // 第二筆點數比較少：猜第三個、換過去夾成第二個，猜對就要標對
        let two = json!({"runs": [
            {"compute": 1e15, "points": [{"params": 1e6, "tokens": 1e8, "loss": [2.0]},
                {"params": 4e6, "tokens": 4e7, "loss": [1.9]}, {"params": 1e7, "tokens": 1e7, "loss": [2.1]}]},
            {"compute": 4e15, "points": [{"params": 1e6, "tokens": 4e8, "loss": [2.0]},
                {"params": 1e7, "tokens": 5e7, "loss": [1.5]}]}]});
        let mut s = Scale::new(&two).unwrap();
        s.set("guess", 2.0);
        s.set("show", 0.0);
        assert_eq!(s.readout()[1].tone, Tone::Good);
        s.set("guess", 1.0);
        assert_eq!(s.readout()[1].tone, Tone::Bad);
        s.set("guess", 2.0);
        s.set("run", 1.0);
        s.set("guess", 0.0);
        s.set("guess", 2.0);
        s.set("show", 0.0);
        assert!(s.readout()[0].value.starts_with("1000 萬參數、5000 萬"));
        assert_eq!(s.readout()[1].tone, Tone::Bad);
        s.set("guess", 0.0);
        assert_eq!(s.readout()[1].tone, Tone::Good);
        let empty = Math::new("scale", &json!({"runs": []})).unwrap();
        assert_eq!(empty.parts()[0].lines[0].value, "未量");
        super::super::tests::clean(&empty, 1);
        assert!(Math::new("scale", &json!({})).is_none());
    }
}
