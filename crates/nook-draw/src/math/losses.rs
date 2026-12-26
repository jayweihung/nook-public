//! 什麼時候該停（eval-1）：真的訓練出來的訓練、驗證兩條線，和三次訓練猜哪條是哪個。
//! 數字全部從 `params.runs` 來，三次照順序：資料太少、剛好、模型太小；沒有數字就不畫。
use super::deriv::Axes;
use super::*;

const PLOT_H: f64 = 230.0;
const SMALL_H: f64 = 112.0;
/// 小圖上面留給「甲　猜：…」那一行，曲線畫在它下面
const HEAD: f64 = 22.0;
const ROWS_MAX: usize = 2000;
const KINDS: [&str; 3] = ["資料太少", "剛好", "模型太小"];
/// 畫面上的甲、乙、丙各是哪一次（`KINDS` 的索引），不照順序才要猜
const ORDER: [usize; 3] = [2, 0, 1];
const NAMES: [&str; 3] = ["甲", "乙", "丙"];
const WHY: [&str; 3] = [
    "訓練一直降、驗證回頭往上：資料少到可以背起來",
    "兩條都降、靠得近",
    "兩條貼在一起、都停在高處：模型裝不下",
];

#[derive(Clone, Copy, Debug, PartialEq)]
struct Row {
    step: f64,
    train: f64,
    val: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Losses {
    runs: [Vec<Row>; 3],
    /// 看的是甲乙丙哪一條
    run: usize,
    /// 游標停在第幾步
    at: f64,
    /// 每一條猜了什麼：0 還沒猜，1 起是 `KINDS`
    guess: [usize; 3],
    grab: bool,
}

/// 步數要一路變大、loss 要是有限的非負數
fn rows(v: &Value) -> Option<Vec<Row>> {
    let list = v.as_array()?;
    if !(2..=ROWS_MAX).contains(&list.len()) {
        return None;
    }
    let num = |v: &Value| v.as_f64().filter(|x| x.is_finite() && *x >= 0.0);
    let out: Vec<Row> = list
        .iter()
        .map(|r| {
            Some(Row {
                step: num(&r["step"])?,
                train: num(&r["train"])?,
                val: num(&r["val"])?,
            })
        })
        .collect::<Option<_>>()?;
    out.windows(2).all(|p| p[0].step < p[1].step).then_some(out)
}

impl Losses {
    pub(super) fn new(params: &Value) -> Option<Losses> {
        let list = params["runs"].as_array().filter(|l| l.len() == 3)?;
        let runs = [rows(&list[0])?, rows(&list[1])?, rows(&list[2])?];
        let at = runs[ORDER[0]][0].step;
        Some(Losses {
            runs,
            run: 0,
            at,
            guess: [0; 3],
            grab: false,
        })
    }

    fn rows(&self) -> &[Row] {
        &self.runs[ORDER[self.run]]
    }

    /// 游標那一步最近的一筆
    fn now(&self) -> Row {
        *self
            .rows()
            .iter()
            .min_by(|a, b| {
                (a.step - self.at)
                    .abs()
                    .total_cmp(&(b.step - self.at).abs())
            })
            .expect("至少兩筆")
    }

    fn lowest(&self) -> Row {
        *self
            .rows()
            .iter()
            .min_by(|a, b| a.val.total_cmp(&b.val))
            .expect("至少兩筆")
    }

    /// 三次同一把尺，才比得出高低
    fn axes(&self, w: f64, h: f64) -> Axes {
        let all = self.runs.iter().flatten();
        let (mut lo, mut hi, mut first, mut last) = (f64::MAX, 0.0f64, f64::MAX, 0.0f64);
        for r in all {
            lo = lo.min(r.train).min(r.val);
            hi = hi.max(r.train).max(r.val);
            first = first.min(r.step);
            last = last.max(r.step);
        }
        let pad = ((hi - lo) * 0.08).max(0.01);
        Axes::new(w, h, (first, last), (lo - pad, hi + pad))
    }

    fn curves(&self, a: &Axes, rows: &[Row], c: &WaveColors, out: &mut Vec<Prim>) {
        let train: Vec<(f64, f64)> = rows.iter().map(|r| (r.step, r.train)).collect();
        let val: Vec<(f64, f64)> = rows.iter().map(|r| (r.step, r.val)).collect();
        a.path(out, &train, c.c.accent, 2.0, false);
        a.path(out, &val, c.z, 2.0, false);
    }

    fn draw_one(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let a = self.axes(w, PLOT_H);
        // 縱軸兩個刻度：三次裡最高和最低的 loss
        let all = || self.runs.iter().flatten().flat_map(|r| [r.train, r.val]);
        let (lo, hi) = all().fold((f64::MAX, 0.0f64), |(l, h), v| (l.min(v), h.max(v)));
        for v in [lo, hi] {
            let (x, y) = a.at(self.rows()[0].step, v);
            segment(out, (x, y), (w, y), c.c.line, 1.0, true);
            text(out, num(v, 2), x - 4.0, y, c.c.muted, TextAlign::Right);
        }
        self.curves(&a, self.rows(), c, out);
        let low = self.lowest();
        let (x, y) = a.at(low.step, low.val);
        dot_at(out, x, y, 5.0, c.z);
        let now = self.now();
        let (x, top) = (a.at(now.step, 0.0).0, 24.0);
        segment(out, (x, top), (x, PLOT_H - 16.0), c.x, 1.0, true);
        for (v, color) in [(now.train, c.c.accent), (now.val, c.z)] {
            let (x, y) = a.at(now.step, v);
            dot_at(out, x, y, 4.0, color);
        }
        text(out, "訓練", 0.0, 10.0, c.c.accent, TextAlign::Left);
        text(out, "驗證", 44.0, 10.0, c.z, TextAlign::Left);
        let said = format!("第 {} 步", num(now.step, 0));
        text(out, said, w, 10.0, c.c.fg, TextAlign::Right);
        let end = format!(
            "到第 {} 步",
            num(self.rows()[self.rows().len() - 1].step, 0)
        );
        text(out, end, w, PLOT_H - 7.0, c.c.muted, TextAlign::Right);
    }

    fn draw_three(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let a = self.axes(w, SMALL_H - HEAD);
        for i in 0..3 {
            let top = i as f64 * SMALL_H;
            let on = i == self.run;
            let tone = if on { c.c.accent } else { c.c.line };
            frame_w(
                out,
                1.0,
                top + 2.0,
                w - 2.0,
                SMALL_H - 4.0,
                tone,
                if on { 2.5 } else { 1.0 },
            );
            let mut inner = Vec::new();
            self.curves(&a, &self.runs[ORDER[i]], c, &mut inner);
            out.extend(inner.into_iter().map(|p| lower(p, top + HEAD)));
            let guess = match self.guess[i] {
                0 => "還沒猜".to_string(),
                g => format!("猜：{}", KINDS[g - 1]),
            };
            let said = format!("{}　{guess}", NAMES[i]);
            text(out, said, w - 8.0, top + 14.0, c.c.fg, TextAlign::Right);
        }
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

impl Panel for Losses {
    fn parts(&self) -> Vec<Part> {
        let which = || Knob::Pick {
            key: "run".into(),
            label: "看哪一次".into(),
            options: NAMES.iter().map(|n| n.to_string()).collect(),
            at: self.run,
        };
        let rows = self.rows();
        let (now, low) = (self.now(), self.lowest());
        let guess = self.guess[self.run];
        let verdict = if guess == 0 {
            line(NAMES[self.run], "先猜是哪一種", Tone::Plain)
        } else if guess - 1 == ORDER[self.run] {
            line("猜對了", WHY[guess - 1], Tone::Good)
        } else {
            line("不是這個", "看兩條線隔多遠、最後停在多高", Tone::Bad)
        };
        vec![
            Part {
                knobs: vec![
                    which(),
                    Knob::Slide {
                        key: "at".into(),
                        label: "游標在第幾步".into(),
                        lo: rows[0].step,
                        hi: rows[rows.len() - 1].step,
                        step: rows[1].step - rows[0].step,
                        v: now.step,
                        text: num(now.step, 0),
                    },
                ],
                lines: vec![
                    line("訓練 loss", num(now.train, 3), Tone::Plain),
                    line("驗證 loss", num(now.val, 3), Tone::Plain),
                    line("驗證－訓練", num(now.val - now.train, 3), Tone::Plain),
                    line(
                        "驗證最低",
                        format!("第 {} 步：{}", num(low.step, 0), num(low.val, 3)),
                        Tone::Good,
                    ),
                ],
            },
            Part {
                knobs: vec![
                    which(),
                    Knob::Pick {
                        key: "guess".into(),
                        label: "猜它是".into(),
                        options: std::iter::once("還沒猜")
                            .chain(KINDS)
                            .map(str::to_string)
                            .collect(),
                        at: guess,
                    },
                ],
                lines: vec![verdict],
            },
        ]
    }

    fn height(&self, part: usize, _w: f64) -> f64 {
        match part {
            0 => PLOT_H,
            _ => 3.0 * SMALL_H,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => self.draw_one(w, c, &mut out),
            1 => self.draw_three(w, c, &mut out),
            _ => {}
        }
        out
    }

    fn down(&mut self, part: usize, w: f64, x: f64, y: f64) -> bool {
        // 游標那兩點抓得到；圖上別的地方要能捲頁面，點一下跳過去走 tap
        self.grab = part == 0 && {
            let (a, now) = (self.axes(w, PLOT_H), self.now());
            near(&[a.at(now.step, now.train), a.at(now.step, now.val)], x, y).is_some()
        };
        self.grab
    }

    fn tap(&mut self, part: usize, w: f64, x: f64, y: f64) {
        match part {
            0 => self.set("at", self.axes(w, PLOT_H).back(x)),
            1 if y >= 0.0 => self.set("run", (y / SMALL_H).floor().min(2.0)),
            _ => {}
        }
    }

    fn drag(&mut self, _part: usize, w: f64, x: f64, _y: f64) {
        if self.grab {
            self.set("at", self.axes(w, PLOT_H).back(x));
        }
    }

    fn up(&mut self) {
        self.grab = false;
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "at" => {
                self.at = v;
                self.at = self.now().step;
            }
            "run" => {
                self.run = (v.round().max(0.0) as usize).min(2);
                self.at = self.now().step;
            }
            "guess" => self.guess[self.run] = (v.round().max(0.0) as usize).min(KINDS.len()),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"run": self.run, "at": self.at, "guess": self.guess})
    }

    fn load(&mut self, v: &Value) {
        for key in ["run", "at"] {
            if let Some(x) = v[key].as_f64() {
                self.set(key, x);
            }
        }
        if let Some(list) = v["guess"].as_array() {
            for (slot, g) in self.guess.iter_mut().zip(list) {
                *slot = (g.as_u64().unwrap_or(0) as usize).min(KINDS.len());
            }
        }
    }

    fn seen(&self) -> Vec<String> {
        let (now, low) = (self.now(), self.lowest());
        let guessed = match self.guess[self.run] {
            0 => "還沒猜".to_string(),
            g => format!(
                "猜「{}」（{}）",
                KINDS[g - 1],
                if g - 1 == ORDER[self.run] {
                    "對"
                } else {
                    "不對"
                }
            ),
        };
        vec![
            format!(
                "看訓練{}：第 {} 步訓練 {}、驗證 {}；驗證最低在第 {} 步（{}）",
                NAMES[self.run],
                num(now.step, 0),
                num(now.train, 3),
                num(now.val, 3),
                num(low.step, 0),
                num(low.val, 3)
            ),
            format!("{}：{guessed}", NAMES[self.run]),
        ]
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::tests::clean;
    use super::*;

    /// 測試用的假曲線（不是量出來的）
    pub(crate) fn params() -> Value {
        let run = |f: &dyn Fn(f64) -> (f64, f64)| -> Vec<Value> {
            (0..=40)
                .map(|i| {
                    let (train, val) = f(f64::from(i) / 40.0);
                    json!({"step": i * 50, "train": train, "val": val})
                })
                .collect()
        };
        json!({"runs": [
            run(&|x| (4.2 - 3.6 * x, 4.2 - 5.0 * x + 4.6 * x * x)),
            run(&|x| (4.2 - 2.6 * x + 0.9 * x * x, 4.25 - 2.5 * x + 0.9 * x * x)),
            run(&|x| (4.2 - 1.6 * x + 0.8 * x * x, 4.22 - 1.6 * x + 0.8 * x * x)),
        ]})
    }

    fn new() -> Math {
        Math::new("losses", &params()).unwrap()
    }

    #[test]
    fn needs_real_numbers() {
        assert!(Math::new("losses", &Value::Null).is_none());
        assert!(Math::new("losses", &json!({"runs": [[], [], []]})).is_none());
        let back = json!([{"step": 50, "train": 1, "val": 1}, {"step": 0, "train": 1, "val": 1}]);
        assert!(Math::new("losses", &json!({"runs": [back, back, back]})).is_none());
    }

    #[test]
    fn guess_and_lowest() {
        let mut m = new();
        m.set("run", 1.0);
        // 乙是資料太少那次：驗證先降後升
        assert_eq!(m.parts()[0].lines[3].value, "第 1100 步：2.841");
        m.set("guess", 2.0);
        assert_eq!(m.parts()[1].lines[0].label, "不是這個");
        m.set("guess", 1.0);
        assert_eq!(m.parts()[1].lines[0].label, "猜對了");
    }

    #[test]
    fn cursor_snaps_and_state_returns() {
        let mut m = new();
        m.set("at", 9999.0);
        assert_eq!(m.save()["at"], json!(2000.0));
        m.set("at", 130.0);
        assert_eq!(m.save()["at"], json!(150.0));
        m.tap(1, 330.0, 10.0, SMALL_H * 2.5);
        m.set("guess", 3.0);
        clean(&m, 2);
        let mut n = new();
        n.load(&m.save());
        assert_eq!(n.save(), m.save());
    }
}
