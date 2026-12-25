//! 虛擬示波器（#936）：模擬機用 ngspice 算一顆邏輯閘的電壓曲線（flow=spice），三種負載一次算完，
//! 上升、下降、延遲都由後端量好；這裡只收資料、讀某一刻的電壓、縮放平移時間窗。時間都是 ns。

use serde::{Deserialize, Serialize};

/// 時間窗最窄 1 ps（再放大只剩一條斜線）
const MIN_WIN: f64 = 0.001;

/// GET /runs/{id} 的 `spice`；也是快取檔 `spice.scope` 的內容
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Spice {
    pub cell: String,
    pub vdd: f64,
    /// 製程快慢的角落（tt 是典型）
    pub corner: String,
    pub temp_c: f64,
    pub loads: Vec<Load>,
}

/// 輸出掛多大的電容（像後面接了幾顆閘）跑出來的一份
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Load {
    pub load_ff: f64,
    /// 取樣時間，間隔不一定一樣
    pub t: Vec<f64>,
    pub signals: Vec<Signal>,
    pub measure: Measure,
    pub marks: Vec<Mark>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Signal {
    pub name: String,
    pub input: bool,
    pub v: Vec<f64>,
}

/// 量不到的是 None
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Measure {
    pub rise_ps: Option<f64>,
    pub fall_ps: Option<f64>,
    pub delay_fall_ps: Option<f64>,
    pub delay_rise_ps: Option<f64>,
    pub vmax: Option<f64>,
    pub vmin: Option<f64>,
}

/// 一個量測量的是哪一段
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Mark {
    /// rise、fall、delay_rise、delay_fall
    pub kind: String,
    pub t0: f64,
    pub t1: f64,
}

/// 量測表的列：(key，跟 Mark 的 kind 同名)、標題、怎麼量的
pub const ROWS: [(&str, &str, &str); 6] = [
    (
        "delay_fall",
        "往下的延遲",
        "輸入過一半，到輸出往下過一半，差多久",
    ),
    (
        "delay_rise",
        "往上的延遲",
        "輸入過一半，到輸出往上過一半，差多久",
    ),
    ("fall", "下降時間", "輸出從 90% 掉到 10% 要多久"),
    ("rise", "上升時間", "輸出從 10% 爬到 90% 要多久"),
    ("vmax", "最高電壓", "輸出衝到最高幾伏特（會比電源高一點點）"),
    ("vmin", "最低電壓", "輸出掉到最低幾伏特（會比 0 低一點點）"),
];

impl Measure {
    pub(crate) fn get(&self, key: &str) -> Option<f64> {
        match key {
            "rise" => self.rise_ps,
            "fall" => self.fall_ps,
            "delay_fall" => self.delay_fall_ps,
            "delay_rise" => self.delay_rise_ps,
            "vmax" => self.vmax,
            "vmin" => self.vmin,
            _ => None,
        }
        .filter(|v| v.is_finite())
    }

    /// 寫在表上的：`34.2 ps`、`1.83 V`；量不到是 `—`
    pub fn text(&self, key: &str) -> String {
        match self.get(key) {
            None => "—".into(),
            Some(v) if key.starts_with('v') => format!("{v:.2} V"),
            Some(v) => format!("{v:.1} ps"),
        }
    }
}

impl Load {
    /// 整段的時間；沒有點、或只有一個點是 None
    pub fn range(&self) -> Option<(f64, f64)> {
        let (a, b) = (*self.t.first()?, *self.t.last()?);
        (b > a).then_some((a, b))
    }

    /// 這條線在 t 的電壓（兩個取樣點中間照直線算）；範圍外、沒資料是 None
    pub fn at(&self, sig: usize, t: f64) -> Option<f64> {
        let v = &self.signals.get(sig)?.v;
        let i = self.t.partition_point(|x| *x < t);
        let b = *v.get(i)?;
        if i == 0 {
            return (*self.t.first()? == t).then_some(b);
        }
        let (t0, t1, a) = (self.t[i - 1], self.t[i], v[i - 1]);
        Some(a + (b - a) * ((t - t0) / (t1 - t0)))
    }

    pub fn mark(&self, kind: &str) -> Option<&Mark> {
        self.marks.iter().find(|m| m.kind == kind && m.t1 > m.t0)
    }

    /// 負載的名字：`5 fF`
    pub fn label(&self) -> String {
        format!("{} fF", self.load_ff)
    }

    /// 時間照順序、每條線的點數跟時間一樣多、都是正常的數字
    pub(crate) fn sound(&self) -> bool {
        self.range().is_some()
            && self.t.iter().all(|t| t.is_finite())
            && self.t.windows(2).all(|w| w[0] < w[1])
            && !self.signals.is_empty()
            && (self.signals.iter())
                .all(|s| s.v.len() == self.t.len() && s.v.iter().all(|v| v.is_finite()))
    }
}

impl Spice {
    /// 壞的那份負載拿掉；一份都不剩就說沒有曲線
    pub fn checked(mut self) -> Result<Self, String> {
        self.loads.retain(Load::sound);
        if self.loads.is_empty() || !(self.vdd.is_finite() && self.vdd > 0.) {
            return Err("這筆沒有算出電壓曲線，展開 log 看原因".into());
        }
        Ok(self)
    }

    /// 讀快取檔
    pub fn open(path: &std::path::Path) -> Result<Self, String> {
        let b = std::fs::read(path).map_err(|e| format!("讀不到：{e}"))?;
        serde_json::from_slice::<Self>(&b)
            .map_err(|_| "不是示波器的檔".to_string())?
            .checked()
    }

    /// 先看中間那份負載
    pub fn first(&self) -> usize {
        self.loads.len() / 2
    }

    /// 條件一行：`inv · 電源 1.8 V · 製程 tt · 27 °C`
    pub fn setup(&self) -> String {
        format!(
            "{} · 電源 {} V · 製程 {} · {} °C",
            self.cell, self.vdd, self.corner, self.temp_c
        )
    }

    /// 給 Natasha 的內容：條件、三種負載的量測表、畫面這段和游標那一刻的電壓
    pub fn tell(&self, load: usize, win: (f64, f64), cursor: Option<f64>, max: usize) -> String {
        let mut out = format!("示波器（ngspice 算的電壓曲線）：{}\n", self.setup());
        for l in &self.loads {
            let row: Vec<String> = (ROWS.iter())
                .map(|(k, name, _)| format!("{name} {}", l.measure.text(k)))
                .collect();
            out += &format!("輸出掛 {}：{}\n", l.label(), row.join("、"));
        }
        if let Some(l) = self.loads.get(load) {
            out += &format!(
                "他正在看輸出掛 {} 的，畫面是 {}–{}\n",
                l.label(),
                time(win.0),
                time(win.1)
            );
            let at: Vec<String> = (l.signals.iter().enumerate())
                .filter_map(|(i, s)| Some(format!("{} {:.2} V", s.name, l.at(i, cursor?)?)))
                .collect();
            if let (Some(c), false) = (cursor, at.is_empty()) {
                out += &format!("游標在 {}：{}\n", time(c), at.join("、"));
            }
        }
        out.chars().take(max).collect()
    }
}

/// 時間：不到 1 ns 寫 ps
pub fn time(ns: f64) -> String {
    if ns.abs() < 1. {
        format!("{:.1} ps", ns * 1000.)
    } else {
        format!("{ns:.4} ns")
    }
}

/// 以 `at` 為中心縮放（k 小於 1 是放大），不超出整段
pub fn zoom(win: (f64, f64), at: f64, k: f64, range: (f64, f64)) -> (f64, f64) {
    let (full, span) = (range.1 - range.0, win.1 - win.0);
    let want = (span * k).clamp(MIN_WIN.min(full), full);
    let at = at.clamp(win.0, win.1);
    fit(at - (at - win.0) / span * want, want, range)
}

/// 平移 dt
pub fn pan(win: (f64, f64), dt: f64, range: (f64, f64)) -> (f64, f64) {
    fit(win.0 + dt, win.1 - win.0, range)
}

/// 放大到 a–b 這段，兩邊各留一段空；窗不超出整段
pub fn around(a: f64, b: f64, range: (f64, f64)) -> (f64, f64) {
    let want = ((b - a) * 3.).clamp(MIN_WIN.min(range.1 - range.0), range.1 - range.0);
    fit((a + b - want) / 2., want, range)
}

fn fit(start: f64, span: f64, range: (f64, f64)) -> (f64, f64) {
    let s = start.min(range.1 - span).max(range.0);
    (s, s + span)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spice() -> Spice {
        serde_json::from_value(json!({
            "cell": "inv", "vdd": 1.8, "corner": "tt", "temp_c": 27,
            "loads": [
                {"load_ff": 1, "t": [0, 1], "signals": [{"name": "A", "input": true, "v": [0, 1.8]}],
                 "measure": {"rise_ps": 20.04}, "marks": []},
                {"load_ff": 5, "t": [0, 1, 1.5, 3],
                 "signals": [{"name": "A", "input": true, "v": [0, 1.8, 1.8, 1.8]},
                             {"name": "Y", "input": false, "v": [1.8, 1.8, 0, 0]}],
                 "measure": {"rise_ps": null, "fall_ps": 34.21, "vmax": 1.834},
                 "marks": [{"kind": "fall", "t0": 1.05, "t1": 1.45}, {"kind": "rise", "t0": 2, "t1": 2}]},
                {"load_ff": 20, "t": [0, 1], "signals": [{"name": "A", "input": true, "v": [0]}]}
            ]
        }))
        .unwrap()
    }

    // mutation：少一個點的負載沒拿掉 → at 會索引到別的時間；內插用前一點的值 → 0.9 變 1.8
    #[test]
    fn 讀電壓_量測() {
        let s = spice().checked().unwrap();
        assert_eq!(s.loads.len(), 2, "點數對不上的那份拿掉");
        let l = &s.loads[1];
        assert!((l.at(1, 1.25).unwrap() - 0.9).abs() < 1e-9);
        assert_eq!(l.at(1, 0.), Some(1.8));
        assert_eq!(l.at(1, 3.), Some(0.));
        assert_eq!(
            (l.at(1, 3.1), l.at(1, -0.1), l.at(9, 1.)),
            (None, None, None)
        );
        assert_eq!(l.measure.text("fall"), "34.2 ps");
        assert_eq!(l.measure.text("rise"), "—");
        assert_eq!(l.measure.text("vmax"), "1.83 V");
        assert!(l.mark("fall").is_some());
        assert!(l.mark("rise").is_none(), "沒有長度的不能放大過去");
    }

    #[test]
    fn 壞資料不開() {
        assert!(Spice::default().checked().is_err());
        for t in [json!([0, 0]), json!([1, 0])] {
            let mut s = spice();
            s.loads.truncate(1);
            s.loads[0].t = serde_json::from_value(t).unwrap();
            assert!(s.checked().is_err(), "時間沒往前");
        }
        let mut s = spice();
        s.vdd = 0.;
        assert!(s.checked().is_err());
    }

    // mutation：fit 只擋左邊 → 右邊超出；縮放不以滑鼠為準 → 0.5 那點跑掉
    #[test]
    fn 縮放平移不超出整段() {
        let r = (0., 4.);
        let w = zoom(r, 1., 0.5, r);
        assert_eq!(w, (0.5, 2.5), "滑鼠那裡的時間不動");
        assert_eq!(zoom(w, 1., 100., r), r);
        assert_eq!(pan(w, 10., r), (2., 4.));
        assert_eq!(pan(w, -10., r), (0., 2.));
        let tiny = zoom(w, 1., 1e-9, r);
        assert!((tiny.1 - tiny.0 - MIN_WIN).abs() < 1e-9);
        assert_eq!(around(1., 1.5, r), (0.5, 2.));
        assert_eq!(around(0., 1., r), (0., 3.), "靠邊的往裡推");
    }

    #[test]
    fn 給_natasha_的() {
        let s = spice().checked().unwrap();
        let t = s.tell(1, (0., 3.), Some(1.25), 9999);
        assert!(t.contains("inv · 電源 1.8 V · 製程 tt · 27 °C"));
        assert!(t.contains("輸出掛 5 fF") && t.contains("下降時間 34.2 ps"));
        assert!(t.contains("游標在 1.2500 ns：A 1.80 V、Y 0.90 V"), "{t}");
        assert_eq!(s.tell(1, (0., 3.), None, 5).chars().count(), 5);
    }
}
