//! 分兩類的四格（cls-1）：每封簡訊一個點，照模型給「垃圾」的機率排在 0 到 1 上，拖門檻。
//! 點從 `params.data`（`[[是垃圾 0／1, 機率], …]`，沒看過的測試資料）來；沒給就用示範資料。
use super::sample::lot;
use super::*;

/// 全部資料裡垃圾和全部的則數（SMS Spam）：「照原本比例」照這個抽
const SPAM: usize = 747;
const ALL: usize = 5574;
const ROWS_MAX: usize = 20_000;
const HEAD: f64 = 22.0;
const LANE: f64 = 104.0;
const AXIS: f64 = 56.0;
const PAD: f64 = 14.0;
const DOT: f64 = 5.0;
const BAR_ROW: f64 = 46.0;
const MIXES: [&str; 2] = ["一半一半", "照原本比例"];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Confuse {
    /// 垃圾、正常各自的機率
    spam: Vec<f64>,
    ham: Vec<f64>,
    mix: usize,
    cut: f64,
    grab: bool,
    /// 沒給實測資料，畫的是示範資料
    demo: bool,
}

/// 四格的則數
#[derive(Clone, Copy, Debug, PartialEq)]
struct Four {
    hit: usize,
    miss: usize,
    wrong: usize,
    pass: usize,
}

impl Four {
    fn all(self) -> usize {
        self.hit + self.miss + self.wrong + self.pass
    }

    fn accuracy(self) -> f64 {
        (self.hit + self.pass) as f64 / self.all() as f64
    }

    /// 沒有一封被判垃圾 → 算不出來
    fn precision(self) -> Option<f64> {
        let said = self.hit + self.wrong;
        (said > 0).then(|| self.hit as f64 / said as f64)
    }

    fn recall(self) -> f64 {
        self.hit as f64 / (self.hit + self.miss) as f64
    }

    /// 全部都猜「正常」的準確率
    fn lazy(self) -> f64 {
        (self.wrong + self.pass) as f64 / self.all() as f64
    }
}

/// 示範資料（不是量出來的）：垃圾多半靠右、正常多半靠左，兩邊都有幾封跑到中間
fn demo() -> Value {
    let row = |label: u64, i: u64| {
        let u = lot(0x1210_c000 + label, i);
        let p = if label == 1 {
            1.0 - u * u * u
        } else {
            u * u * u
        };
        json!([label, (p * 1000.0).round() / 1000.0])
    };
    let spam = (0..150).map(|i| row(1, i));
    spam.chain((0..969).map(|i| row(0, i))).collect()
}

fn percent(v: f64) -> String {
    format!("{}%", num(v * 100.0, 1))
}

/// 平均間隔抽 `n` 個（固定的，每次一樣）
fn spread(list: &[f64], n: usize) -> impl Iterator<Item = f64> + '_ {
    let n = n.min(list.len());
    (0..n).map(move |i| list[i * list.len() / n])
}

impl Confuse {
    pub(super) fn new(params: &Value) -> Option<Confuse> {
        let (given, stand) = (&params["data"], demo());
        let list = if given.is_null() { &stand } else { given };
        let list = list.as_array().filter(|l| l.len() <= ROWS_MAX)?;
        let (mut spam, mut ham) = (Vec::new(), Vec::new());
        for row in list {
            let [label, p] = row.as_array()?.as_slice() else {
                return None;
            };
            let p = p.as_f64().filter(|p| (0.0..=1.0).contains(p))?;
            match label.as_u64()? {
                1 => spam.push(p),
                0 => ham.push(p),
                _ => return None,
            }
        }
        (!spam.is_empty() && !ham.is_empty()).then_some(Confuse {
            spam,
            ham,
            mix: 0,
            cut: 0.5,
            grab: false,
            demo: given.is_null(),
        })
    }

    /// 現在這個比例用到幾封（垃圾, 正常）
    fn take(&self) -> (usize, usize) {
        let (s, h) = (self.spam.len(), self.ham.len());
        if self.mix == 0 {
            (s.min(h), s.min(h))
        } else if s * (ALL - SPAM) > h * SPAM {
            // 垃圾比原本多：正常全用，垃圾少拿
            (((h * SPAM + (ALL - SPAM) / 2) / (ALL - SPAM)).max(1), h)
        } else {
            (s, ((s * (ALL - SPAM) + SPAM / 2) / SPAM).min(h))
        }
    }

    fn four(&self) -> Four {
        let (s, h) = self.take();
        let hit = spread(&self.spam, s).filter(|&p| p >= self.cut).count();
        let wrong = spread(&self.ham, h).filter(|&p| p >= self.cut).count();
        Four {
            hit,
            miss: s - hit,
            wrong,
            pass: h - wrong,
        }
    }

    fn x(w: f64, p: f64) -> f64 {
        PAD + p * (w - 2.0 * PAD)
    }

    fn p(w: f64, x: f64) -> f64 {
        (x - PAD) / (w - 2.0 * PAD)
    }

    /// 一道點：同一直行往上疊，疊不下就擠
    fn lane(&self, w: f64, list: &[f64], n: usize, base: f64, color: u32, out: &mut Vec<Prim>) {
        let cols = (((w - 2.0 * PAD) / DOT).floor() as usize).max(1);
        let mut high = vec![0usize; cols];
        let at: Vec<(usize, usize)> = spread(list, n)
            .map(|p| {
                let c = ((p * cols as f64) as usize).min(cols - 1);
                high[c] += 1;
                (c, high[c] - 1)
            })
            .collect();
        let tallest = high.iter().copied().max().unwrap_or(1).max(1);
        let step = DOT.min((LANE - DOT) / tallest as f64);
        let width = (w - 2.0 * PAD) / cols as f64;
        let r = DOT / 2.0 - 0.3;
        let mut path = Vec::with_capacity(at.len() * 3);
        for (c, k) in at {
            let x = PAD + (c as f64 + 0.5) * width;
            let y = base - r - k as f64 * step;
            path.push(PathOp::MoveTo(x + r, y));
            path.push(PathOp::Arc(x, y, r, 0.0, std::f64::consts::TAU, false));
            path.push(PathOp::Close);
        }
        out.push(Prim::Fill {
            path,
            color: css(color),
        });
    }

    fn draw_dots(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let (s, h) = self.take();
        let f = self.four();
        let lanes = [
            (
                &self.spam,
                s,
                "漏掉",
                f.miss,
                "抓對",
                f.hit,
                "真的是垃圾",
                c.z,
            ),
            (
                &self.ham,
                h,
                "放對",
                f.pass,
                "錯怪",
                f.wrong,
                "真的正常",
                c.c.accent,
            ),
        ];
        for (i, (list, n, low, low_n, up, up_n, name, color)) in lanes.into_iter().enumerate() {
            let top = i as f64 * (HEAD + LANE);
            let y = top + HEAD / 2.0;
            text(
                out,
                format!("{low} {low_n}"),
                2.0,
                y,
                c.c.fg,
                TextAlign::Left,
            );
            text(
                out,
                format!("{name} {n} 封"),
                w / 2.0,
                y,
                color,
                TextAlign::Center,
            );
            text(
                out,
                format!("{up} {up_n}"),
                w - 2.0,
                y,
                c.c.fg,
                TextAlign::Right,
            );
            let base = top + HEAD + LANE;
            segment(out, (PAD, base), (w - PAD, base), c.c.line, 1.0, false);
            self.lane(w, list, n, base, color, out);
        }
        let bottom = 2.0 * (HEAD + LANE);
        let x = Self::x(w, self.cut);
        // 兩道各畫一段，不蓋到上面那排字
        for i in 0..2 {
            let top = i as f64 * (HEAD + LANE);
            segment(
                out,
                (x, top + HEAD),
                (x, top + HEAD + LANE),
                c.c.fg,
                2.0,
                true,
            );
        }
        dot_at(out, x, bottom, 7.0, c.c.fg);
        let y = bottom + 24.0;
        text(out, "0", PAD, y, c.c.muted, TextAlign::Center);
        text(out, "1", w - PAD, y, c.c.muted, TextAlign::Center);
        let said = format!("門檻 {}：右邊判垃圾", num(self.cut, 2));
        text(out, said, w / 2.0, y, c.c.fg, TextAlign::Center);
        if self.demo {
            let said = "示範資料，不是實測";
            text(out, said, w / 2.0, y + 20.0, c.c.muted, TextAlign::Center);
        }
    }

    fn scores(&self) -> [(&'static str, Option<f64>); 4] {
        let f = self.four();
        [
            ("準確率", Some(f.accuracy())),
            ("精確率", f.precision()),
            ("召回率", Some(f.recall())),
            ("全部猜正常的準確率", Some(f.lazy())),
        ]
    }

    fn draw_bars(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        for (i, (name, v)) in self.scores().into_iter().enumerate() {
            let top = i as f64 * BAR_ROW;
            text(out, name, 2.0, top + 10.0, c.c.fg, TextAlign::Left);
            let said = v.map_or("算不出來（沒有一封被判垃圾）".into(), percent);
            text(out, said, w - 2.0, top + 10.0, c.c.fg, TextAlign::Right);
            frame(out, 2.0, top + 22.0, w - 4.0, 16.0, c.c.line);
            if let Some(v) = v {
                let color = if i == 3 { c.c.muted } else { c.c.accent };
                fill(out, 2.0, top + 22.0, (w - 4.0) * v, 16.0, color);
            }
        }
    }
}

impl Panel for Confuse {
    fn parts(&self) -> Vec<Part> {
        let mix = || Knob::Pick {
            key: "mix".into(),
            label: "兩類比例".into(),
            options: MIXES.iter().map(|m| m.to_string()).collect(),
            at: self.mix,
        };
        // 兩段各一支滑桿，key 不同、值同一個
        let cut = |key: &str| Knob::Slide {
            key: key.into(),
            label: "門檻".into(),
            lo: 0.0,
            hi: 1.0,
            step: 0.01,
            v: self.cut,
            text: num(self.cut, 2),
        };
        let f = self.four();
        let scores = self.scores();
        vec![
            Part {
                knobs: vec![cut("cut"), mix()],
                lines: vec![
                    line("抓對（垃圾判垃圾）", f.hit.to_string(), Tone::Good),
                    line("漏掉（垃圾放過）", f.miss.to_string(), Tone::Bad),
                    line("錯怪（正常判垃圾）", f.wrong.to_string(), Tone::Bad),
                    line("放對（正常放過）", f.pass.to_string(), Tone::Good),
                ],
            },
            Part {
                knobs: vec![cut("cut2"), mix()],
                lines: scores
                    .into_iter()
                    .map(|(name, v)| line(name, v.map_or("算不出來".into(), percent), Tone::Plain))
                    .collect(),
            },
        ]
    }

    fn height(&self, part: usize, _w: f64) -> f64 {
        match part {
            0 => 2.0 * (HEAD + LANE) + AXIS,
            _ => 4.0 * BAR_ROW,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => self.draw_dots(w, c, &mut out),
            1 => self.draw_bars(w, c, &mut out),
            _ => {}
        }
        out
    }

    fn down(&mut self, part: usize, w: f64, x: f64, _y: f64) -> bool {
        // 只有門檻線左右 22 抓得到，其他地方要能捲頁面
        self.grab = part == 0 && (x - Self::x(w, self.cut)).abs() <= GRAB;
        self.grab
    }

    fn tap(&mut self, part: usize, w: f64, x: f64, _y: f64) {
        if part == 0 {
            self.set("cut", Self::p(w, x));
        }
    }

    fn drag(&mut self, _part: usize, w: f64, x: f64, _y: f64) {
        if self.grab {
            self.set("cut", Self::p(w, x));
        }
    }

    fn up(&mut self) {
        self.grab = false;
    }

    fn set(&mut self, key: &str, v: f64) {
        if !v.is_finite() {
            return;
        }
        match key {
            "cut" | "cut2" => self.cut = (v.clamp(0.0, 1.0) * 100.0).round() / 100.0,
            "mix" => self.mix = usize::from(v >= 0.5),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"cut": self.cut, "mix": self.mix})
    }

    fn load(&mut self, v: &Value) {
        for key in ["cut", "mix"] {
            if let Some(x) = v[key].as_f64() {
                self.set(key, x);
            }
        }
    }

    fn seen(&self) -> Vec<String> {
        let (s, h) = self.take();
        let f = self.four();
        let scores: Vec<String> = self
            .scores()
            .into_iter()
            .map(|(name, v)| format!("{name} {}", v.map_or("算不出來".into(), percent)))
            .collect();
        let mut out = vec![
            format!(
                "{}：垃圾 {s} 封、正常 {h} 封，門檻 {}",
                MIXES[self.mix],
                num(self.cut, 2)
            ),
            format!(
                "抓對 {}、漏掉 {}、錯怪 {}、放對 {}",
                f.hit, f.miss, f.wrong, f.pass
            ),
            scores.join("、"),
        ];
        if self.demo {
            out.push("畫的是示範資料，不是實測".into());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::clean;
    use super::*;

    /// 垃圾 `hit` 封判得到、`miss` 封漏掉；正常 `wrong` 封錯怪、`pass` 封放對
    fn params(hit: usize, miss: usize, wrong: usize, pass: usize) -> Value {
        let rows: Vec<Value> = [
            (hit, 1, 0.9),
            (miss, 1, 0.1),
            (wrong, 0, 0.8),
            (pass, 0, 0.05),
        ]
        .into_iter()
        .flat_map(|(n, label, p)| std::iter::repeat_n(json!([label, p]), n))
        .collect();
        json!({ "data": rows })
    }

    fn values(m: &Math, part: usize) -> Vec<String> {
        m.parts()[part]
            .lines
            .iter()
            .map(|l| l.value.clone())
            .collect()
    }

    #[test]
    fn demo_until_measured_and_bad_data_is_none() {
        let m = Math::new("confuse", &Value::Null).unwrap();
        assert!(m.seen().last().unwrap().contains("示範資料"));
        clean(&m, 2);
        let m = Math::new("confuse", &params(1, 1, 1, 1)).unwrap();
        assert!(!m.seen().join("").contains("示範資料"));
        for bad in [
            json!({"data": []}),
            json!({"data": [[1, 0.5]]}),
            json!({"data": [[1, 0.5], [0, 1.5]]}),
            json!({"data": [[1, 0.5], [2, 0.5]]}),
        ] {
            assert!(Math::new("confuse", &bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn quiz_numbers() {
        let mut m = Math::new("confuse", &params(70, 5, 10, 90)).unwrap();
        m.set("mix", 1.0);
        // 原本比例下垃圾太多：正常全用（100），垃圾抽 15
        assert_eq!(m.seen()[0], "照原本比例：垃圾 15 封、正常 100 封，門檻 0.5");
        // 四格：剛好 75 對 75
        let mut m = Math::new("confuse", &params(70, 5, 10, 65)).unwrap();
        assert_eq!(values(&m, 0), ["70", "5", "10", "65"]);
        assert_eq!(values(&m, 1)[1..3], ["87.5%", "93.3%"]);
        // 全部都猜正常：5,574 則裡 747 則垃圾
        m = Math::new("confuse", &params(747, 0, 0, 4827)).unwrap();
        m.set("mix", 1.0);
        assert_eq!(values(&m, 1)[3], "86.6%");
        // 打開是一半一半，86.6% 不先露出來
        m.set("mix", 0.0);
        assert_eq!(values(&m, 1)[3], "50%");
    }

    #[test]
    fn nothing_flagged_is_said_in_words() {
        let m = &mut Math::new("confuse", &params(1, 1, 0, 2)).unwrap();
        m.set("cut2", 1.0);
        assert_eq!(values(m, 1)[1], "算不出來");
        clean(m, 2);
    }

    #[test]
    fn drag_the_cut_and_keep_it() {
        let mut m = Math::new("confuse", &params(3, 1, 1, 3)).unwrap();
        assert!(!m.down(0, 330.0, 20.0, 50.0));
        assert!(m.down(0, 330.0, 165.0 + 20.0, 50.0));
        m.drag(0, 330.0, 330.0 - PAD, 50.0);
        m.up();
        assert_eq!(m.save()["cut"], json!(1.0));
        m.tap(0, 330.0, PAD, 50.0);
        assert_eq!(values(&m, 0), ["4", "0", "4", "0"]);
        let mut n = Math::new("confuse", &params(3, 1, 1, 3)).unwrap();
        n.load(&m.save());
        assert_eq!(n.save(), m.save());
        n.load(&json!({"cut": "x"}));
        assert_eq!(n.save(), m.save());
        clean(&n, 2);
    }
}
