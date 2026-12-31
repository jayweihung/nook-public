//! 學習率怎麼找才公平（sweep-1）：兩種設定 × 學習率 × 種子，一次訓練是一格，只有 12 次額度，用完才能
//! 翻開全部。格子裡是量到的 loss（build.params）；`"nan"`、`"blown"` 是炸掉，null 是沒量。
use super::inference::{index, press, saved};
use super::*;

const QUOTA: usize = 12;
const SEEDS: usize = 3;
const HEAD: f64 = 44.0;
const ROW: f64 = 30.0;
const LEFT: f64 = 76.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Cell {
    Loss(f64),
    Blown,
    Unmeasured,
}

impl Cell {
    fn show(self) -> String {
        match self {
            Cell::Loss(v) => num(v, 3),
            Cell::Blown => "炸掉".into(),
            Cell::Unmeasured => "未量".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Setting {
    name: String,
    cells: Vec<[Cell; SEEDS]>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Sweep {
    lrs: Vec<f64>,
    budget: usize,
    settings: Vec<Setting>,
    at: usize,
    /// 跑過的格子：(設定, 學習率, 種子)
    ran: Vec<(usize, usize, usize)>,
    shown: bool,
}

impl Sweep {
    pub(super) fn new(params: &Value) -> Option<Self> {
        let lrs: Vec<f64> = params["lrs"]
            .as_array()?
            .iter()
            .map(|v| v.as_f64().filter(|x| x.is_finite() && *x > 0.0))
            .collect::<Option<_>>()?;
        if !(2..=8).contains(&lrs.len()) {
            return None;
        }
        let settings: Vec<Setting> = params["settings"]
            .as_array()?
            .iter()
            .take(2)
            .map(|s| {
                let cells = (0..lrs.len())
                    .map(|i| {
                        std::array::from_fn(|seed| {
                            let v = &s["loss"][i][seed];
                            match v.as_f64() {
                                Some(x) if x.is_finite() => Cell::Loss(x),
                                _ if v == "nan" || v == "blown" => Cell::Blown,
                                _ => Cell::Unmeasured,
                            }
                        })
                    })
                    .collect();
                Some(Setting {
                    name: s["name"].as_str()?.chars().take(12).collect(),
                    cells,
                })
            })
            .collect::<Option<_>>()?;
        (!settings.is_empty()).then_some(Self {
            lrs,
            budget: params["budget"]
                .as_u64()
                .map_or(QUOTA, |v| v.clamp(1, 48) as usize),
            settings,
            at: 0,
            ran: vec![],
            shown: false,
        })
    }

    fn lr(&self, i: usize) -> String {
        format!("{:e}", self.lrs[i])
    }

    fn known(&self, s: usize, lr: usize, seed: usize) -> bool {
        self.shown || self.ran.contains(&(s, lr, seed))
    }

    /// 看得到的種子平均；有一顆炸掉整個學習率算失敗
    fn mean(&self, s: usize, lr: usize) -> Option<f64> {
        let mut seen = vec![];
        for seed in 0..SEEDS {
            match self.settings[s].cells[lr][seed] {
                _ if !self.known(s, lr, seed) => {}
                Cell::Loss(v) => seen.push(v),
                Cell::Blown => return None,
                Cell::Unmeasured => {}
            }
        }
        (!seen.is_empty()).then(|| seen.iter().sum::<f64>() / seen.len() as f64)
    }

    fn best(&self, s: usize) -> Option<(usize, f64)> {
        (0..self.lrs.len())
            .filter_map(|i| Some((i, self.mean(s, i)?)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// 翻開全部之前要跑滿幾次
    fn quota(&self) -> usize {
        self.budget
            .min(self.settings.len() * self.lrs.len() * SEEDS)
    }

    fn mean_text(&self, s: usize, lr: usize) -> String {
        match self.mean(s, lr) {
            Some(v) => num(v, 3),
            None if self.settings[s].cells[lr].contains(&Cell::Blown) => "失敗".into(),
            None => "未量".into(),
        }
    }

    /// 沒有一個學習率算得出平均時，說清楚是哪一種
    fn nothing(&self, s: usize) -> &'static str {
        let seen: Vec<Cell> = (0..self.lrs.len())
            .flat_map(|lr| (0..SEEDS).map(move |seed| (lr, seed)))
            .filter(|&(lr, seed)| self.known(s, lr, seed))
            .map(|(lr, seed)| self.settings[s].cells[lr][seed])
            .collect();
        let blown = seen.contains(&Cell::Blown);
        let loss = seen.iter().any(|c| matches!(c, Cell::Loss(_)));
        match (seen.is_empty(), blown, loss) {
            (true, ..) => "還沒跑",
            (_, true, true) => "跑過的學習率都有炸掉的",
            (_, true, false) => "跑過的都炸掉",
            _ => "未量",
        }
    }

    /// 翻開後並排兩種比法
    fn compare(&self) -> Vec<Line> {
        let [a, b] = [0, 1].map(|s| self.best(s));
        let (Some(a), Some(b), [first, second, ..]) = (a, b, self.settings.as_slice()) else {
            return vec![];
        };
        vec![
            line(
                format!("同一個學習率 {} 比", self.lr(a.0)).as_str(),
                format!(
                    "{} {}、{} {}",
                    first.name,
                    self.mean_text(0, a.0),
                    second.name,
                    self.mean_text(1, a.0)
                ),
                Tone::Plain,
            ),
            line(
                "各自挑最好的比",
                format!(
                    "{} {}（{}）、{} {}（{}）",
                    first.name,
                    num(a.1, 3),
                    self.lr(a.0),
                    second.name,
                    num(b.1, 3),
                    self.lr(b.0)
                ),
                Tone::Plain,
            ),
        ]
    }

    fn readout(&self) -> Vec<Line> {
        let mut out = vec![line(
            "用掉的訓練",
            format!("{}／{}", self.ran.len(), self.quota()),
            Tone::Plain,
        )];
        let title = if self.shown {
            "全部種子平均後最好"
        } else {
            "照你跑的最好"
        };
        for (s, setting) in self.settings.iter().enumerate() {
            let value = self.best(s).map_or_else(
                || self.nothing(s).into(),
                |(i, v)| format!("學習率 {}，loss {}", self.lr(i), num(v, 3)),
            );
            out.push(line(
                format!("{}：{title}", setting.name).as_str(),
                value,
                Tone::Plain,
            ));
        }
        if self.shown && self.settings.len() > 1 {
            out.extend(self.compare());
        }
        out
    }
}

impl Panel for Sweep {
    fn parts(&self) -> Vec<Part> {
        let mut knobs = vec![];
        if self.settings.len() > 1 {
            knobs.push(Knob::Pick {
                key: "setting".into(),
                label: "設定".into(),
                options: self.settings.iter().map(|s| s.name.clone()).collect(),
                at: self.at,
            });
        }
        if self.ran.len() >= self.quota() {
            knobs.push(press("show", "翻開全部"));
        }
        knobs.push(press("reset", "重新分配"));
        vec![Part {
            knobs,
            lines: self.readout(),
        }]
    }

    fn height(&self, _part: usize, _w: f64) -> f64 {
        HEAD + ROW * self.lrs.len() as f64 + 4.0
    }

    fn prims(&self, _part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let setting = &self.settings[self.at];
        text(
            &mut out,
            "點一格＝跑一次訓練",
            10.0,
            12.0,
            c.c.muted,
            TextAlign::Left,
        );
        let cw = (w - LEFT - 10.0) / (SEEDS + 1) as f64;
        for (k, name) in ["種子 1", "種子 2", "種子 3", "平均"]
            .into_iter()
            .enumerate()
        {
            let x = LEFT + cw * (k as f64 + 0.5);
            text(&mut out, name, x, 32.0, c.c.muted, TextAlign::Center);
        }
        text(&mut out, "學習率", 10.0, 32.0, c.c.muted, TextAlign::Left);
        let best = self.best(self.at).map(|b| b.0);
        for (lr, cells) in setting.cells.iter().enumerate() {
            let top = HEAD + ROW * lr as f64;
            let mid = top + ROW / 2.0;
            text(&mut out, self.lr(lr), 10.0, mid, c.c.fg, TextAlign::Left);
            for (seed, stored) in cells.iter().enumerate() {
                let x = LEFT + cw * seed as f64;
                frame(&mut out, x + 2.0, top + 2.0, cw - 4.0, ROW - 4.0, c.c.line);
                if self.known(self.at, lr, seed) {
                    let cell = *stored;
                    let color = if cell == Cell::Blown { c.z } else { c.c.fg };
                    text(
                        &mut out,
                        cell.show(),
                        x + cw / 2.0,
                        mid,
                        color,
                        TextAlign::Center,
                    );
                }
            }
            let any = (0..SEEDS).any(|s| self.known(self.at, lr, s));
            if any {
                let value = self.mean(self.at, lr);
                let blown =
                    (0..SEEDS).any(|s| self.known(self.at, lr, s) && cells[s] == Cell::Blown);
                let shown = match value {
                    Some(v) => num(v, 3),
                    None if blown => "失敗".into(),
                    None => "未量".into(),
                };
                let x = LEFT + cw * SEEDS as f64;
                if best == Some(lr) {
                    frame_w(
                        &mut out,
                        x + 2.0,
                        top + 2.0,
                        cw - 4.0,
                        ROW - 4.0,
                        c.c.accent,
                        2.0,
                    );
                }
                text(
                    &mut out,
                    shown,
                    x + cw / 2.0,
                    mid,
                    c.c.fg,
                    TextAlign::Center,
                );
            }
        }
        out
    }

    fn tap(&mut self, _part: usize, w: f64, x: f64, y: f64) {
        let cw = (w - LEFT - 10.0) / (SEEDS + 1) as f64;
        if x < LEFT || y < HEAD || cw <= 0.0 {
            return;
        }
        let (seed, lr) = (((x - LEFT) / cw) as usize, ((y - HEAD) / ROW) as usize);
        if seed < SEEDS && lr < self.lrs.len() {
            self.set("run", (self.at * 100 + lr * 10 + seed) as f64);
        }
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "setting" => self.at = index(v, self.settings.len() - 1),
            "show" => self.shown |= self.ran.len() >= self.quota(),
            "reset" => {
                self.ran.clear();
                self.shown = false;
            }
            // 百位是設定、十位是學習率、個位是種子
            "run" => {
                let n = v.max(0.0) as usize;
                let cell = (n / 100, n / 10 % 10, n % 10);
                let real =
                    cell.0 < self.settings.len() && cell.1 < self.lrs.len() && cell.2 < SEEDS;
                if real && self.ran.len() < self.quota() && !self.ran.contains(&cell) && !self.shown
                {
                    self.ran.push(cell);
                }
            }
            _ => {}
        }
    }

    fn save(&self) -> Value {
        let ran: Vec<usize> = self
            .ran
            .iter()
            .map(|c| c.0 * 100 + c.1 * 10 + c.2)
            .collect();
        json!({"setting": self.at, "ran": ran, "shown": self.shown})
    }

    fn load(&mut self, v: &Value) {
        self.at = saved(v, "setting", 0, self.settings.len() - 1);
        self.ran.clear();
        self.shown = false;
        for n in v["ran"].as_array().into_iter().flatten() {
            if let Some(n) = n.as_u64() {
                self.set("run", n as f64);
            }
        }
        self.shown = v["shown"] == true && self.ran.len() >= self.quota();
    }

    fn seen(&self) -> Vec<String> {
        self.readout()
            .iter()
            .map(|l| format!("{} {}", l.label, l.value))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> Value {
        json!({"lrs": [1e-4, 3e-4, 1e-3], "settings": [
            {"name": "基準", "loss": [[2.0, 2.0, 2.0], [1.5, 2.6, 2.5], [1.2, "nan", null]]},
            {"name": "RMSNorm", "loss": [[1.9, 1.9, 1.9], [1.8, 1.8, 1.8], [3.0, "blown", 3.0]]}]})
    }

    // mutation：額度沒擋、沒用完就翻得開、單顆最低當最好、炸掉的略過 → 紅
    #[test]
    fn 一顆種子會選錯_炸掉算失敗() {
        let mut s = Sweep::new(&params()).unwrap();
        let (w, cw) = (330.0, (330.0 - LEFT - 10.0) / 4.0);
        let at = |lr: usize, seed: usize| {
            (
                LEFT + cw * (seed as f64 + 0.5),
                HEAD + ROW * (lr as f64 + 0.5),
            )
        };
        for (lr, seed) in [(0, 0), (1, 0)] {
            let (x, y) = at(lr, seed);
            s.tap(0, w, x, y);
        }
        assert_eq!(s.best(0).unwrap().0, 1);
        s.set("show", 0.0);
        assert!(!s.shown && !format!("{:?}", s.parts()).contains("翻開全部"));
        for n in [1, 2, 11, 12, 20, 21, 22, 100, 101, 102, 110, 111] {
            s.set("run", f64::from(n));
        }
        assert_eq!(s.ran.len(), QUOTA);
        s.set("show", 0.0);
        assert!(s.shown);
        assert_eq!(s.best(0).unwrap().0, 0);
        assert_eq!((s.mean(0, 2), s.mean(1, 2)), (None, None));
        assert_eq!(s.best(1).unwrap().0, 1);
        let r = s.readout();
        assert_eq!(r[3].value, "基準 2、RMSNorm 1.9");
        assert_eq!(r[4].value, "基準 2（1e-4）、RMSNorm 1.8（3e-4）");
        // 跑過全炸掉、沒量、沒跑各講各的
        let odd = json!({"lrs": [1e-3, 1e-2], "settings": [
            {"name": "基準", "loss": [[1.5, 1.5, 1.5], ["nan", "blown", "nan"]]},
            {"name": "RMSNorm", "loss": [[null, null, null], [2.0, 2.0, 2.0]]}]});
        let mut o = Sweep::new(&odd).unwrap();
        assert_eq!(o.readout()[1].value, "還沒跑");
        o.set("run", 10.0);
        assert_eq!(o.readout()[1].value, "跑過的都炸掉");
        o.set("run", 100.0);
        assert_eq!(o.readout()[2].value, "未量");
        for n in [0, 1, 2, 11, 12, 101, 102, 110, 111, 112] {
            o.set("run", f64::from(n));
        }
        o.set("show", 0.0);
        assert_eq!(o.readout()[3].value, "基準 1.5、RMSNorm 未量");
        let mut m = Math::new("sweep", &params()).unwrap();
        super::super::tests::clean(&m, 1);
        for n in [0, 1, 2, 10, 11, 12, 20, 21, 22, 100, 101, 122] {
            m.set("run", f64::from(n));
        }
        m.set("show", 0.0);
        super::super::tests::clean(&m, 1);
        let mut again = Math::new("sweep", &params()).unwrap();
        again.load(&m.save());
        assert_eq!(again, m);
    }
}
