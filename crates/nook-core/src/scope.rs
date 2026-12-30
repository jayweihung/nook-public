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
    /// 頻率響應（`kind=ac`）：有這三個就沒有 `t`、`signals`
    pub freq_hz: Vec<f64>,
    pub gain_db: Vec<f64>,
    pub phase_deg: Vec<f64>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Signal {
    pub name: String,
    pub input: bool,
    /// "A" 是電流（值是安培），沒寫是電壓
    pub unit: String,
    pub v: Vec<f64>,
}

impl Signal {
    pub fn amps(&self) -> bool {
        self.unit == "A"
    }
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
    // 會自己跳的（555，kind astable）：頻率、一個週期、1 和 0 各多久、1 占幾成、通電後第一段 1、電容電壓上下
    pub freq_hz: Option<f64>,
    pub period_us: Option<f64>,
    pub high_us: Option<f64>,
    pub low_us: Option<f64>,
    pub duty_pct: Option<f64>,
    pub first_high_us: Option<f64>,
    pub c_max: Option<f64>,
    pub c_min: Option<f64>,
    // 整流（kind rectifier）：伏特、安培；ipeak_a 是穩態的峰值，inrush_a 是開機第一下
    pub ripple_v: Option<f64>,
    pub vavg_v: Option<f64>,
    pub ipeak_a: Option<f64>,
    pub iavg_a: Option<f64>,
    pub piv_v: Option<f64>,
    pub f3db_hz: Option<f64>,
    pub phase_at_f3db_deg: Option<f64>,
    pub slope_db_dec: Option<f64>,
    pub inrush_a: Option<f64>,
}

/// 一個量測量的是哪一段
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Mark {
    /// rise、fall、delay_rise、delay_fall
    pub kind: String,
    pub t0: f64,
    pub t1: f64,
    /// ripple 那段的最低、最高電壓
    pub lo: Option<f64>,
    pub hi: Option<f64>,
    /// f3db 那一點：頻率、增益、相位
    pub f: Option<f64>,
    pub gain_db: Option<f64>,
    pub phase_deg: Option<f64>,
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

/// 會自己跳的電路（sweep 的 kind 是 astable）的量測表
pub const ASTABLE: [(&str, &str, &str); 8] = [
    ("freq", "頻率", "一秒跳幾次（1 加 0 算一次）"),
    ("period", "週期", "一次 1 加一次 0 共多久"),
    ("high", "1 的時間", "輸出是 1 多久（電容在充電）"),
    ("low", "0 的時間", "輸出是 0 多久（電容在放電）"),
    ("duty", "1 占幾成", "1 的時間除以週期"),
    (
        "first_high",
        "第一段 1",
        "一通電電容從 0 開始充，第一段 1 比較長",
    ),
    ("c_max", "電容最高", "電容充到最高幾伏特（約電源的 2/3）"),
    ("c_min", "電容最低", "電容放到最低幾伏特（約電源的 1/3）"),
];

/// 整流加濾波電容（sweep 的 kind 是 rectifier）的量測表
pub const RECTIFIER: [(&str, &str, &str); 6] = [
    ("ripple", "漣波", "輸出穩下來以後，最高減最低"),
    ("vavg", "平均輸出", "輸出電壓的平均"),
    ("ipeak", "二極體峰值電流", "穩下來以後，充電那一下最大"),
    ("iavg", "二極體平均電流", "一個週期平均下來"),
    ("piv", "逆向峰值電壓", "二極體不通時要擋住的最大電壓"),
    ("inrush", "開機衝流", "剛通電、電容是空的，第一下的電流"),
];

/// 頻率響應（低通這種）的量測表
pub const AC: [(&str, &str, &str); 3] = [
    ("f3db", "截止頻率", "增益比低頻少 3 dB 的地方"),
    ("phase_at_f3db", "截止頻率的相位", "輸出比輸入慢幾度"),
    (
        "slope_db_dec",
        "每十倍頻的斜率",
        "過了截止以後，頻率乘 10 增益變多少",
    ),
];

/// 這種電路的量測表：astable 用 [`ASTABLE`]、rectifier 用 [`RECTIFIER`]，其他（邏輯閘、電阻電容）用 [`ROWS`]
pub fn rows(kind: &str) -> &'static [(&'static str, &'static str, &'static str)] {
    match kind {
        "astable" => &ASTABLE,
        "rectifier" => &RECTIFIER,
        "ac" => &AC,
        _ => &ROWS,
    }
}

/// 後端寫的量測名（題目的 `sweep_row`：`rise_ps`、`freq_hz`）去掉單位，變成表上的 key
pub fn row_key(name: &str) -> &str {
    ["_ps", "_us", "_hz", "_pct", "_v", "_a", "_deg"]
        .iter()
        .find_map(|u| name.strip_suffix(u))
        .unwrap_or(name)
}

impl Measure {
    pub(crate) fn get(&self, key: &str) -> Option<f64> {
        match key {
            "rise" => self.rise_ps,
            "fall" => self.fall_ps,
            "delay_fall" => self.delay_fall_ps,
            "delay_rise" => self.delay_rise_ps,
            "vmax" => self.vmax,
            "vmin" => self.vmin,
            "freq" => self.freq_hz,
            "period" => self.period_us,
            "high" => self.high_us,
            "low" => self.low_us,
            "duty" => self.duty_pct,
            "first_high" => self.first_high_us,
            "c_max" => self.c_max,
            "c_min" => self.c_min,
            "ripple" => self.ripple_v,
            "vavg" => self.vavg_v,
            "ipeak" => self.ipeak_a,
            "iavg" => self.iavg_a,
            "piv" => self.piv_v,
            "inrush" => self.inrush_a,
            "f3db" => self.f3db_hz,
            "phase_at_f3db" => self.phase_at_f3db_deg,
            "slope_db_dec" => self.slope_db_dec,
            _ => None,
        }
        .filter(|v| v.is_finite())
    }

    /// 寫在表上的：`34.2 ps`、`1.83 V`；量不到是 `—`
    pub fn text(&self, key: &str) -> String {
        self.get(key).map_or("—".into(), |v| Self::say(key, v))
    }

    /// 這一項的一個值（量到的、手算的）寫成字
    pub fn say(key: &str, v: f64) -> String {
        match key {
            _ if key.starts_with('v') || key.starts_with("c_") => format!("{v:.2} V"),
            "piv" | "ripple" => format!("{v:.2} V"),
            "ipeak" | "iavg" | "inrush" => amps(v),
            "freq" | "f3db" => hz(v),
            "phase_at_f3db" => format!("{v:.1}°"),
            "slope_db_dec" => format!("{v:.1} dB"),
            "duty" => format!("{v:.1}%"),
            "period" | "high" | "low" | "first_high" => us(v),
            _ => format!("{v:.1} ps"),
        }
    }

    /// 時間類的量測：數字越大越慢（拿來寫「慢了幾倍」）；電壓、頻率、比例不算
    pub fn slow_key(key: &str) -> bool {
        matches!(
            key,
            "rise"
                | "fall"
                | "delay_rise"
                | "delay_fall"
                | "period"
                | "high"
                | "low"
                | "first_high"
        )
    }
}

/// 電流（安培）：`137 mA`、`1.2 A`、`85 µA`，三位有效數字
pub fn amps(v: f64) -> String {
    let (v, u) = match v.abs() {
        a if a >= 1. => (v, "A"),
        a if a >= 1e-3 || a == 0. => (v * 1e3, "mA"),
        _ => (v * 1e6, "µA"),
    };
    format!("{} {u}", sig3(v))
}

/// 頻率：`6.87 kHz`、`680 Hz`，三位有效數字
pub fn hz(v: f64) -> String {
    let (v, u) = match v.abs() {
        a if a >= 1e6 => (v / 1e6, "MHz"),
        a if a >= 1e3 => (v / 1e3, "kHz"),
        _ => (v, "Hz"),
    };
    format!("{} {u}", sig3(v))
}

/// 量到的時間（後端給 µs）：`146 µs`、`1.46 ms`、`850 ns`
fn us(v: f64) -> String {
    match v.abs() {
        a if a < 1. => format!("{} ns", sig3(v * 1e3)),
        a if a < 1e3 => format!("{} µs", sig3(v)),
        _ => format!("{} ms", sig3(v / 1e3)),
    }
}

/// 三位有效數字，不補多的 0：`146`、`6.87`、`0.25`
fn sig3(v: f64) -> String {
    if v == 0. || !v.is_finite() {
        return format!("{v}");
    }
    let d = (2 - v.abs().log10().floor() as i32).max(0) as usize;
    let s = format!("{v:.d$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

impl Load {
    /// 整段的時間；沒有點、或只有一個點是 None
    pub fn is_ac(&self) -> bool {
        !self.freq_hz.is_empty()
    }

    /// 橫軸的頭尾：時間（ns）；頻率響應是 log10(Hz)
    pub fn range(&self) -> Option<(f64, f64)> {
        if self.is_ac() {
            let (a, b) = (self.freq_hz.first()?.log10(), self.freq_hz.last()?.log10());
            return (b > a).then_some((a, b));
        }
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

    /// 放大到量的那段：週期、頻率、1 占幾成沒有自己的標記，看一個 1 加一個 0
    pub fn span(&self, key: &str) -> Option<(f64, f64)> {
        let one = |k| self.mark(k).map(|m| (m.t0, m.t1));
        match key {
            "period" | "freq" | "duty" => {
                let (a, b) = (one("high")?, one("low")?);
                Some((a.0.min(b.0), a.1.max(b.1)))
            }
            k => one(k),
        }
    }

    /// 負載的名字：`5 fF`
    pub fn label(&self) -> String {
        format!("{} fF", self.load_ff)
    }

    /// 時間照順序、每條線的點數跟時間一樣多、都是正常的數字
    pub(crate) fn sound(&self) -> bool {
        if self.is_ac() {
            let n = self.freq_hz.len();
            return self.range().is_some()
                && self.freq_hz[0] > 0.
                && self.freq_hz.windows(2).all(|w| w[0] < w[1])
                && [&self.gain_db, &self.phase_deg]
                    .iter()
                    .all(|v| v.len() == n && v.iter().all(|x| x.is_finite()));
        }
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

/// 時間：不到 1 ns 寫 ps；到 1 µs 以上換 µs、ms（555 一段可以長到幾十 ms）
pub fn time(ns: f64) -> String {
    match ns.abs() {
        a if a < 1. => format!("{:.1} ps", ns * 1000.),
        a if a < 1e3 => format!("{ns:.4} ns"),
        a if a < 1e6 => format!("{} µs", sig3(ns / 1e3)),
        _ => format!("{} ms", sig3(ns / 1e6)),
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
