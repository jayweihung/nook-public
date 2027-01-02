//! 一份工作要多少電（課 chip-dft-02）：每 10 ms 有一份工作，電壓低就做得慢、做完的空檔就短。
//! 上圖是這 10 ms 的功率，面積就是能量；下圖是五種電壓各要多少、哪一種最省。
use super::inference::{index, saved, seen, BLANK};
use super::*;

const VOLT: [f64; 5] = [0.6, 0.7, 0.8, 0.9, 1.0];
/// 做完以後：時脈照跑、時脈停住、整塊斷電
const IDLE: [&str; 3] = ["時脈照跑", "時脈停住", "整塊斷電"];
const TEMP: [u32; 3] = [25, 55, 85];
/// 0.9 V 全速的時候，這份工作占 10 ms 的幾 %
const LOAD: [u32; 3] = [5, 20, 50];
/// 做事的時候，記憶體這些別的東西要一起開著（W）
const OTHER: [f64; 2] = [0.0, 1.0];
const WINDOW: f64 = 10.0;
const PARTS: [&str; 5] = ["做事", "時脈空轉", "漏電", "別的開著", "叫醒"];

const SIDE: f64 = 10.0;
const HEAD: f64 = 44.0;
const ROW: f64 = 22.0;
const PLOT: f64 = 120.0;
/// 功率圖最高畫到幾 W；最費電的設定是 3.9 W
const TOP_W: f64 = 4.0;

/// 這個電壓最快跑幾 MHz：電壓越靠近門檻（0.38 V）慢得越快
fn mhz(v: f64) -> f64 {
    1000.0 / (0.340 * v / (v - 0.38).powf(1.3))
}

/// 一份工作：PARTS 各幾 mJ，做事幾 ms
struct Job {
    parts: [f64; 5],
    busy: f64,
}

impl Job {
    fn total(&self) -> f64 {
        self.parts.iter().sum()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Energy {
    volt: usize,
    idle: usize,
    temp: usize,
    load: usize,
    other: usize,
    /// 換之前一份幾 mJ；來不及是 None
    last: Option<f64>,
}

impl Energy {
    pub(super) fn new(params: &Value) -> Self {
        let pick = |key: &str, list: &[f64], default: usize| {
            let v = params[key].as_f64();
            list.iter().position(|n| v == Some(*n)).unwrap_or(default)
        };
        let idle = ["run", "gate", "off"].iter();
        Self {
            volt: pick("volt", &VOLT, 3),
            idle: (idle.clone().position(|s| params["idle"] == **s)).unwrap_or(0),
            temp: pick("temp", &TEMP.map(f64::from), 1),
            load: pick("load", &LOAD.map(f64::from), 1),
            other: pick("other", &OTHER, 0),
            last: None,
        }
    }

    /// 用第 i 種電壓做這份工作；10 ms 內做不完是 None
    fn job(&self, i: usize) -> Option<Job> {
        let v = VOLT[i];
        // 幾百萬拍；一拍充放 1 nF，所以 V² × 百萬拍就是 mJ
        let beats = f64::from(LOAD[self.load]) / 100.0 * mhz(0.9) * WINDOW / 1000.0;
        let busy = beats / mhz(v) * 1000.0;
        let rest = WINDOW - busy;
        if rest < 0.0 {
            return None;
        }
        let leak = self.leak(v);
        let (run, off) = (self.idle == 0, self.idle == 2);
        let parts = [
            v * v * beats,
            if run { self.spin(v) * rest } else { 0.0 },
            leak * (busy + rest * if off { 0.05 } else { 1.0 }),
            OTHER[self.other] * busy,
            if off { 0.1 * v * v } else { 0.0 },
        ];
        Some(Job { parts, busy })
    }

    /// 漏電（W）：每熱 10 度兩倍
    fn leak(&self, v: f64) -> f64 {
        0.02 * 2f64.powf((f64::from(TEMP[self.temp]) - 25.0) / 10.0) * v
    }

    /// 沒事做、時脈還在跑（W）：時脈線占三成
    fn spin(&self, v: f64) -> f64 {
        0.3 * v * v * mhz(v) / 1000.0
    }

    fn best(&self) -> usize {
        let cost = |i: &usize| self.job(*i).map_or(f64::INFINITY, |j| j.total());
        (0..VOLT.len())
            .min_by(|a, b| cost(a).total_cmp(&cost(b)))
            .unwrap_or(0)
    }

    fn headline(&self) -> String {
        match self.job(self.volt) {
            None => "10 毫秒內做不完".into(),
            Some(j) => format!(
                "做 {} 毫秒，閒 {} 毫秒，一份 {} mJ",
                num(j.busy, 1),
                num(WINDOW - j.busy, 1),
                num(j.total(), 2)
            ),
        }
    }

    fn lines(&self) -> Vec<Line> {
        let job = self.job(self.volt);
        let spent = match &job {
            None => "做不完".into(),
            Some(j) => {
                let now = j.total();
                let moved = match self.last {
                    Some(was) if (now - was).abs() >= 0.005 => {
                        let way = if now > was { "多" } else { "少" };
                        format!("（{way} {}）", num((now - was).abs(), 2))
                    }
                    Some(_) => "（沒變）".into(),
                    None => String::new(),
                };
                format!("{} mJ{moved}", num(now, 2))
            }
        };
        let most = job.as_ref().map_or(BLANK.into(), |j| {
            let i = (0..5).max_by(|a, b| j.parts[*a].total_cmp(&j.parts[*b]));
            let i = i.unwrap_or(0);
            let share = j.parts[i] / j.total() * 100.0;
            format!("{}，{share:.0} %", PARTS[i])
        });
        vec![
            line("結果", self.headline(), Tone::Plain),
            line(
                "最快跑",
                format!("{} MHz", commas(mhz(VOLT[self.volt]).round() as u64)),
                Tone::Plain,
            ),
            line("一份要", spent, Tone::Plain),
            line("花最多在", most, Tone::Plain),
            line(
                "這樣設，最省的電壓",
                format!("{} V", VOLT[self.best()]),
                Tone::Plain,
            ),
        ]
    }

    fn colors(c: &WaveColors) -> [u32; 5] {
        let t = |color, t| mix(c.c.bg, color, t);
        [
            t(c.c.accent, 0.85),
            t(c.c.accent, 0.4),
            t(c.x, 0.8),
            t(c.c.muted, 0.6),
            t(c.z, 0.85),
        ]
    }

    /// 圖例一排放幾個
    fn columns(w: f64) -> usize {
        if w < 480.0 {
            3
        } else {
            5
        }
    }

    fn legend_height(w: f64) -> f64 {
        PARTS.len().div_ceil(Self::columns(w)) as f64 * ROW
    }
}

impl Panel for Energy {
    fn parts(&self) -> Vec<Part> {
        let pick = |key: &str, label: &str, options: Vec<String>, at| Knob::Pick {
            key: key.into(),
            label: label.into(),
            options,
            at,
        };
        vec![Part {
            knobs: vec![
                pick(
                    "volt",
                    "電壓",
                    VOLT.iter().map(|v| format!("{v:.1} V")).collect(),
                    self.volt,
                ),
                pick(
                    "idle",
                    "做完以後",
                    IDLE.map(String::from).to_vec(),
                    self.idle,
                ),
                pick(
                    "temp",
                    "溫度",
                    TEMP.iter().map(|v| format!("{v} °C")).collect(),
                    self.temp,
                ),
                pick(
                    "load",
                    "工作多重（0.9 V 全速要占多久）",
                    LOAD.iter().map(|v| format!("{v} %")).collect(),
                    self.load,
                ),
                pick(
                    "other",
                    "做事時別的要一起開著",
                    vec!["沒有".into(), "記憶體等，1 W".into()],
                    self.other,
                ),
            ],
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, w: f64) -> f64 {
        HEAD + ROW + PLOT + ROW + 10.0 + VOLT.len() as f64 * ROW + 6.0 + Self::legend_height(w)
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let bar = mix(c.c.bg, c.c.accent, 0.18);
        fill(&mut out, SIDE, 4.0, w - 2.0 * SIDE, HEAD - 4.0, bar);
        let mid = 4.0 + (HEAD - 4.0) / 2.0;
        text(
            &mut out,
            self.headline(),
            w / 2.0,
            mid,
            c.c.fg,
            TextAlign::Center,
        );
        let colors = Self::colors(c);

        // 這 10 ms 的功率：左邊做事、右邊閒著
        let (top, left, right) = (HEAD + ROW, SIDE, w - SIDE);
        let floor = top + PLOT;
        let y = HEAD + ROW / 2.0;
        text(
            &mut out,
            "功率（面積就是能量，不含叫醒）",
            left,
            y,
            c.c.muted,
            TextAlign::Left,
        );
        if let Some(j) = self.job(self.volt) {
            let split = left + (right - left) * j.busy / WINDOW;
            let v = VOLT[self.volt];
            let quiet = if self.idle == 2 { 0.05 } else { 1.0 };
            let spin = if self.idle == 0 { self.spin(v) } else { 0.0 };
            let busy = [
                (j.parts[0] / j.busy, 0),
                (self.leak(v), 2),
                (OTHER[self.other], 3),
            ];
            let rest = [(spin, 1), (self.leak(v) * quiet, 2)];
            for (x0, x1, stack) in [(left, split, &busy[..]), (split, right, &rest[..])] {
                let mut y = floor;
                for &(watt, k) in stack.iter().filter(|s| s.0 > 0.0) {
                    let tall = watt / TOP_W * PLOT;
                    y -= tall;
                    fill(&mut out, x0, y, x1 - x0, tall, colors[k]);
                }
            }
        } else {
            let y = top + PLOT / 2.0;
            let said = "這個電壓太慢，10 毫秒到了還沒做完";
            text(&mut out, said, w / 2.0, y, c.c.fg, TextAlign::Center);
        }
        segment(
            &mut out,
            (left, floor),
            (right, floor),
            c.c.muted,
            1.0,
            false,
        );
        let y = floor + ROW / 2.0;
        text(&mut out, "0", left, y, c.c.muted, TextAlign::Left);
        text(&mut out, "10 毫秒", right, y, c.c.muted, TextAlign::Right);

        // 五種電壓各要多少
        let jobs: Vec<_> = (0..VOLT.len()).map(|i| self.job(i)).collect();
        let most = (jobs.iter().flatten()).fold(0.0, |m: f64, j| m.max(j.total()));
        let (from, to) = (left + 48.0, right - 92.0);
        let best = self.best();
        for (i, job) in jobs.iter().enumerate() {
            let y = floor + ROW + 10.0 + i as f64 * ROW;
            let here = i == self.volt;
            if here {
                fill(&mut out, left, y, right - left, ROW, bar);
            }
            let ink = if here { c.c.fg } else { c.c.muted };
            let mid = y + ROW / 2.0;
            let name = format!("{:.1} V", VOLT[i]);
            text(&mut out, name, left + 4.0, mid, ink, TextAlign::Left);
            let Some(j) = job else {
                text(&mut out, "做不完", from, mid, ink, TextAlign::Left);
                continue;
            };
            let mut x = from;
            for (part, color) in j.parts.iter().zip(colors) {
                let wide = part / most * (to - from);
                if wide > 0.0 {
                    fill(&mut out, x, y + 4.0, wide, ROW - 8.0, color);
                }
                x += wide;
            }
            let mark = if i == best { "　最省" } else { "" };
            let said = format!("{:.2}{mark}", j.total());
            text(&mut out, said, to + 6.0, mid, ink, TextAlign::Left);
        }

        let under = floor + ROW + 10.0 + VOLT.len() as f64 * ROW + 6.0;
        let n = Self::columns(w);
        let wide = (right - left) / n as f64;
        for (i, (name, color)) in PARTS.iter().zip(colors).enumerate() {
            let x = left + (i % n) as f64 * wide;
            let y = under + (i / n) as f64 * ROW + ROW / 2.0;
            fill(&mut out, x, y - 5.0, 10.0, 10.0, color);
            text(&mut out, *name, x + 16.0, y, c.c.muted, TextAlign::Left);
        }
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        let before = self.clone();
        match key {
            "volt" => self.volt = index(v, VOLT.len() - 1),
            "idle" => self.idle = index(v, IDLE.len() - 1),
            "temp" => self.temp = index(v, TEMP.len() - 1),
            "load" => self.load = index(v, LOAD.len() - 1),
            "other" => self.other = index(v, OTHER.len() - 1),
            _ => {}
        }
        if *self != before {
            self.last = before.job(before.volt).map(|j| j.total());
        }
    }

    fn save(&self) -> Value {
        json!({"volt": self.volt, "idle": self.idle, "temp": self.temp,
            "load": self.load, "other": self.other})
    }

    fn load(&mut self, v: &Value) {
        self.volt = saved(v, "volt", self.volt, VOLT.len() - 1);
        self.idle = saved(v, "idle", self.idle, IDLE.len() - 1);
        self.temp = saved(v, "temp", self.temp, TEMP.len() - 1);
        self.load = saved(v, "load", self.load, LOAD.len() - 1);
        self.other = saved(v, "other", self.other, OTHER.len() - 1);
        self.last = None;
    }

    fn seen(&self) -> Vec<String> {
        seen(
            format!(
                "{} V、做完{}、{} °C、工作占 {} %、別的一起開著 {} W",
                VOLT[self.volt],
                IDLE[self.idle],
                TEMP[self.temp],
                LOAD[self.load],
                OTHER[self.other]
            ),
            self.parts(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    /// 別的 W、工作 %、溫度、做完以後 | 0.6 到 1.0 V 各幾 mJ | 最省（energy_model.py 印的）
    const TABLE: &str = "
0 5 25 run 1.04 1.78 2.76 3.97 5.43 0.6
0 5 25 gate 0.37 0.48 0.61 0.75 0.90 0.6
0 5 25 off 0.31 0.41 0.53 0.66 0.82 0.6
0 5 55 run 1.88 2.76 3.88 5.23 6.83 0.6
0 5 55 gate 1.21 1.46 1.73 2.01 2.30 0.6
0 5 55 off 0.43 0.52 0.65 0.79 0.95 0.6
0 5 85 run 8.60 10.60 12.84 15.31 18.03 0.6
0 5 85 gate 7.93 9.30 10.69 12.09 13.50 0.6
0 5 85 off 1.42 1.46 1.59 1.77 1.98 0.6
0 20 25 run 1.56 2.50 3.70 5.16 6.89 0.6
0 20 25 gate 1.13 1.51 1.95 2.44 2.99 0.6
0 20 25 off 1.09 1.46 1.90 2.39 2.94 0.6
0 20 55 run 2.40 3.48 4.82 6.42 8.29 0.6
0 20 55 gate 1.97 2.49 3.07 3.70 4.39 0.6
0 20 55 off 1.46 1.78 2.20 2.69 3.24 0.6
0 20 85 run 9.12 11.32 13.78 16.50 19.49 0.6
0 20 85 gate 8.69 10.33 12.03 13.78 15.59 0.6
0 20 85 off 4.40 4.35 4.65 5.11 5.68 0.7
0 50 25 run - 3.94 5.57 7.53 9.83 0.7
0 50 25 gate - 3.56 4.63 5.84 7.18 0.7
0 50 25 off - 3.57 4.63 5.83 7.18 0.7
0 50 55 run - 4.92 6.69 8.79 11.23 0.7
0 50 55 gate - 4.54 5.75 7.10 8.58 0.7
0 50 55 off - 4.30 5.31 6.49 7.84 0.7
0 50 85 run - 12.76 15.65 18.87 22.43 0.7
0 50 85 gate - 12.38 14.71 17.18 19.78 0.7
0 50 85 off - 10.14 10.75 11.79 13.10 0.7
1 5 25 run 2.06 2.51 3.34 4.47 5.87 0.6
1 5 25 gate 1.39 1.21 1.19 1.25 1.34 0.8
1 5 25 off 1.32 1.14 1.11 1.16 1.26 0.8
1 5 55 run 2.90 3.49 4.46 5.73 7.27 0.6
1 5 55 gate 2.23 2.19 2.31 2.51 2.74 0.7
1 5 55 off 1.45 1.26 1.23 1.29 1.39 0.8
1 5 85 run 9.62 11.33 13.42 15.81 18.47 0.6
1 5 85 gate 8.95 10.03 11.27 12.59 13.94 0.6
1 5 85 off 2.44 2.19 2.18 2.27 2.42 0.8
1 20 25 run 5.64 5.43 6.04 7.16 8.66 0.7
1 20 25 gate 5.20 4.43 4.29 4.44 4.76 0.8
1 20 25 off 5.17 4.39 4.24 4.39 4.70 0.8
1 20 55 run 6.48 6.41 7.16 8.42 10.06 0.7
1 20 55 gate 6.04 5.41 5.41 5.70 6.16 0.7
1 20 55 off 5.54 4.71 4.55 4.69 5.01 0.8
1 20 85 run 13.20 14.25 16.12 18.50 21.26 0.6
1 20 85 gate 12.76 13.25 14.37 15.78 17.36 0.6
1 20 85 off 8.48 7.28 6.99 7.11 7.45 0.8
1 50 25 run - 11.25 11.44 12.53 14.25 0.7
1 50 25 gate - 10.87 10.50 10.84 11.60 0.8
1 50 25 off - 10.89 10.50 10.83 11.60 0.8
1 50 55 run - 12.23 12.56 13.79 15.65 0.7
1 50 55 gate - 11.85 11.62 12.10 13.00 0.8
1 50 55 off - 11.61 11.18 11.49 12.26 0.8
1 50 85 run - 20.07 21.52 23.87 26.85 0.7
1 50 85 gate - 19.69 20.58 22.18 24.20 0.7
1 50 85 off - 17.45 16.62 16.79 17.52 0.8
";

    fn at(volt: f64, idle: &str, temp: u32, load: u32, other: u32) -> Energy {
        Energy::new(
            &json!({"volt": volt, "idle": idle, "temp": temp, "load": load, "other": other}),
        )
    }

    // mutation：電壓平方、時脈空轉、每 10 度兩倍、別的開著、叫醒、做不完，任一算錯 → 紅
    #[test]
    fn 跟規格的表一樣() {
        for row in TABLE.trim().lines() {
            let f: Vec<&str> = row.split(' ').collect();
            let n = |i: usize| f[i].parse::<u32>().unwrap();
            let s = at(0.9, f[3], n(2), n(1), n(0));
            for i in 0..5 {
                let got = s.job(i).map_or("-".into(), |j| format!("{:.2}", j.total()));
                assert_eq!(got, f[4 + i], "{row} {}", VOLT[i]);
            }
            assert_eq!(VOLT[s.best()], f[9].parse::<f64>().unwrap(), "{row}");
        }
    }

    fn values(m: &Math) -> Vec<String> {
        m.parts()[0].lines.iter().map(|l| l.value.clone()).collect()
    }

    // mutation：沒寫多多少、重開掉選擇、做不完還寫數字、收了清單外的值 → 紅
    #[test]
    fn 換了寫差多少_做不完講清楚_重開接回() {
        let fresh = || Math::new("energy", &json!({})).unwrap();
        let mut m = fresh();
        assert_eq!(
            values(&m),
            [
                "做 2 毫秒，閒 8 毫秒，一份 6.42 mJ",
                "1,397 MHz",
                "6.42 mJ",
                "時脈空轉，42 %",
                "0.6 V"
            ]
        );
        m.set("idle", 1.0);
        assert_eq!(values(&m)[2], "3.7 mJ（少 2.72）");
        m.set("other", 1.0);
        assert_eq!(values(&m)[2], "5.7 mJ（多 2）");
        super::super::tests::clean(&m, 1);
        m.set("load", 2.0);
        m.set("volt", 0.0);
        assert_eq!(
            values(&m),
            ["10 毫秒內做不完", "685 MHz", "做不完", BLANK, "0.8 V"]
        );
        super::super::tests::clean(&m, 1);
        let seen = m.seen();
        assert_eq!(
            seen[0],
            "0.6 V、做完時脈停住、55 °C、工作占 50 %、別的一起開著 1 W"
        );
        let mut again = fresh();
        again.load(&m.save());
        assert_eq!(again.save(), m.save());
        assert_eq!(again.seen(), seen);
        let odd = json!({"volt": 0.65, "idle": "sleep", "temp": "85", "load": 30, "other": 2});
        assert_eq!(Energy::new(&odd), Energy::new(&json!({})));
    }

    // mutation：字出界或疊在一起、長條或功率畫出框外、面積跟能量對不上 → 紅
    #[test]
    fn 畫在畫面裡_面積就是能量() {
        for w in [328.0, 640.0, 800.0] {
            for (volt, idle, temp, load, other) in [
                (1.0, "run", 85, 50, 1),
                (0.6, "off", 25, 5, 0),
                (0.6, "gate", 25, 50, 1),
                (0.8, "off", 85, 20, 1),
            ] {
                let s = at(volt, idle, temp, load, other);
                let h = s.height(0, w);
                let out = s.prims(0, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                super::super::tests::apart(&out, w, h);
                let (top, floor) = (HEAD + ROW, HEAD + ROW + PLOT);
                let mut area = 0.0;
                for p in &out {
                    if let Prim::Rect {
                        x, y, w: bw, h: bh, ..
                    } = p
                    {
                        assert!(*x >= SIDE - 1e-9 && x + bw <= w - SIDE + 1e-9, "{x} {bw}");
                        assert!(y + bh <= h, "{y} {bh} {h}");
                        if *y >= top && y + bh <= floor + 1e-9 {
                            area += bw * bh;
                        }
                    }
                }
                // 叫醒那一下不畫在功率圖裡，只在下面的長條
                let want = (s.job(s.volt)).map_or(0.0, |j| j.total() - j.parts[4]);
                let got = area / (w - 2.0 * SIDE) * WINDOW / PLOT * TOP_W;
                assert!((got - want).abs() < 1e-6, "{got} {want}");
            }
        }
    }

    /// 看樣子：NOOK_ENERGY_SVG=<資料夾> cargo test -p nook-draw 畫省電樣張 -- --ignored
    #[test]
    #[ignore]
    fn 畫省電樣張() {
        let Some(dir) = std::env::var_os("NOOK_ENERGY_SVG") else {
            return;
        };
        for (name, s, w) in [
            ("dark-wide", at(0.9, "run", 55, 20, 0), 720.0),
            ("dark-narrow", at(0.8, "off", 85, 20, 1), 328.0),
            ("light-wide", at(0.6, "gate", 85, 20, 1), 720.0),
            ("light-narrow", at(0.6, "gate", 55, 50, 1), 328.0),
        ] {
            super::super::tests::sample(&dir, name, &s, w);
        }
    }
}
