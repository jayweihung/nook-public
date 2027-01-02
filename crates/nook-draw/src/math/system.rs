//! 整顆一起看：誰卡住它（#1452，課 chip-ai-sys-01）。一顆假想的 AI 晶片跑大模型寫字，換時脈、批次、
//! HBM 疊數和散熱，看同一時間只有一件事卡住速度：容量、搬權重、算，或是熱到時脈被拉回來。
use super::inference::{index, saved, seen, BLANK};
use super::*;

const CLOCKS: [u32; 3] = [80, 100, 120];
const BATCHES: [u32; 3] = [1, 16, 64];
const STACKS: [u32; 4] = [4, 5, 6, 8];

/// 模型大小（GB）和每人每字要算的量（FLOP）
const MODEL: f64 = 70.0;
const WORK: f64 = 140e9;
/// 時脈 100 % 時每秒算幾次
const PEAK: f64 = 500e12;
/// 每疊 HBM：容量（GB）、頻寬（GB/s）、忙的時候的功率（W）
const STACK_GB: f64 = 16.0;
const STACK_SPEED: f64 = 819.0;
const STACK_W: f64 = 20.0;
/// 電源路上的電阻（Ω）
const PATH: f64 = 70e-6;
/// 晶片溫度上限（°C）和時脈最低降到幾成
const HOT: f64 = 87.0;
const SLOWEST: f64 = 0.5;

const SIDE: f64 = 10.0;
const BAR: f64 = 20.0;
/// 畫面主體的高度；下面接一行註記（窄的拆兩行）
const BODY: f64 = 196.0;
const NOTE: [&str; 2] = ["沒算每個人的對話紀錄（KV cache），", "人多時真的會再慢一點"];
/// 比這窄，註記放不進一行
const WRAP: f64 = 480.0;
/// 溫度條兩端（°C）
const COLD: f64 = 30.0;
const MELT: f64 = 100.0;

#[derive(Clone, Copy)]
struct Run {
    /// 時脈（1.0＝100 %），熱到降過的話是降過的
    clock: f64,
    /// 秒
    fetch: f64,
    think: f64,
    watts: f64,
    amps: f64,
    loss: f64,
    degrees: f64,
}

impl Run {
    fn step(&self) -> f64 {
        self.fetch.max(self.think)
    }
}

fn run(clock: f64, batch: f64, stacks: f64, air: bool) -> Run {
    let fetch = MODEL / (stacks * STACK_SPEED);
    let think = batch * WORK / (PEAK * clock);
    let step = fetch.max(think);
    let volts = 0.8 + 0.5 * (clock - 1.0);
    let ratio = volts / 0.8;
    let core = 130.0 * ratio + 450.0 * ratio * ratio * clock * (think / step);
    let watts = core + STACK_W * stacks * (fetch / step);
    let amps = core / volts;
    Run {
        clock,
        fetch,
        think,
        watts,
        amps,
        loss: amps * amps * PATH,
        degrees: if air {
            30.0 + 0.08 * watts
        } else {
            45.0 + 0.05 * watts
        },
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct System {
    clock: usize,
    batch: usize,
    stacks: usize,
    air: bool,
    /// 換之前的五個數字（放不下時沒有）
    last: Option<[f64; 5]>,
}

impl System {
    pub(super) fn new(params: &Value) -> Self {
        let pick = |key: &str, list: &[u32], default: usize| {
            let v = params[key].as_u64();
            list.iter()
                .position(|n| v == Some(u64::from(*n)))
                .unwrap_or(default)
        };
        Self {
            clock: pick("clock", &CLOCKS, 1),
            batch: pick("batch", &BATCHES, 0),
            stacks: pick("stacks", &STACKS, 2),
            air: params["cool"].as_str() == Some("air"),
            last: None,
        }
    }

    /// 模型放不放得下
    fn fits(&self) -> bool {
        f64::from(STACKS[self.stacks]) * STACK_GB >= MODEL
    }

    /// 實際跑起來的樣子；超過溫度上限就把時脈降到剛好壓在上限
    fn now(&self) -> Run {
        let at = |clock| {
            run(
                clock,
                f64::from(BATCHES[self.batch]),
                f64::from(STACKS[self.stacks]),
                self.air,
            )
        };
        let want = at(f64::from(CLOCKS[self.clock]) / 100.0);
        if want.degrees <= HOT {
            return want;
        }
        let (mut low, mut high) = (SLOWEST, want.clock);
        for _ in 0..50 {
            let mid = (low + high) / 2.0;
            if at(mid).degrees > HOT {
                high = mid;
            } else {
                low = mid;
            }
        }
        at(low)
    }

    fn throttled(&self, r: &Run) -> bool {
        r.clock < f64::from(CLOCKS[self.clock]) / 100.0
    }

    fn stuck(&self) -> &'static str {
        if !self.fits() {
            return "容量";
        }
        let r = self.now();
        if self.throttled(&r) {
            "溫度"
        } else if r.think > r.fetch {
            "算"
        } else {
            "搬"
        }
    }

    fn headline(&self) -> String {
        match self.stuck() {
            "容量" => format!(
                "放不下：要 {MODEL} GB，只有 {} GB",
                f64::from(STACKS[self.stacks]) * STACK_GB
            ),
            "溫度" => {
                let real = self.now().clock * 100.0;
                // 只降一點點時，取整數會看起來沒降
                let digits = usize::from(real.round() >= f64::from(CLOCKS[self.clock]));
                format!("溫度，時脈自己降到 {real:.digits$} %")
            }
            "算" => "算".into(),
            _ => "從 HBM 搬權重".into(),
        }
    }

    /// [每秒幾個字, 每個人每秒幾個字, 功率, 核心電流, 電源路上燒掉]
    fn numbers(&self) -> Option<[f64; 5]> {
        self.fits().then(|| {
            let r = self.now();
            let each = 1.0 / r.step();
            [
                f64::from(BATCHES[self.batch]) * each,
                each,
                r.watts,
                r.amps,
                r.loss,
            ]
        })
    }

    fn lines(&self) -> Vec<Line> {
        let tone = match self.stuck() {
            "容量" => Tone::Bad,
            _ => Tone::Plain,
        };
        let mut out = vec![line("現在卡在", self.headline(), tone)];
        let now = self.numbers();
        for (i, (label, unit, digits)) in [
            ("每秒幾個字（全部人）", "字", 0),
            ("每個人每秒", "字", 1),
            ("功率", "W", 0),
            ("核心電流", "A", 0),
            ("電源路上燒掉", "W", 1),
        ]
        .into_iter()
        .enumerate()
        {
            let value = now.map_or(BLANK.to_string(), |n| {
                let moved = self.last.map_or(String::new(), |l| {
                    let d = n[i] - l[i];
                    if d.abs() < 0.5 / 10f64.powi(digits as i32) {
                        "（沒變）".into()
                    } else {
                        let way = if d > 0.0 { "多" } else { "少" };
                        format!("（{way} {:.digits$} {unit}）", d.abs())
                    }
                });
                format!("{:.digits$} {unit}{moved}", n[i])
            });
            out.push(line(label, value, Tone::Plain));
        }
        out
    }

    /// 一條橫的長條：上面一行字，下面是長條；比另一條短就在空的地方寫「等」
    fn bar(
        w: f64,
        top: f64,
        name: &str,
        ms: f64,
        longest: f64,
        c: &WaveColors,
        out: &mut Vec<Prim>,
    ) {
        // 用畫面上那兩個一位小數相減，加起來才對得上
        let shown = |v: f64| (v * 10.0).round() / 10.0;
        let wait = shown(longest) - shown(ms);
        let mut title = format!("{name} {ms:.1} ms");
        if wait >= 0.05 {
            title = format!("{title}，等 {wait:.1} ms");
        }
        text(out, title, SIDE, top + 8.0, c.c.fg, TextAlign::Left);
        let full = w - 2.0 * SIDE;
        let long = (full * ms / longest).max(2.0);
        let tone = if wait > 0.0 {
            mix(c.c.bg, c.c.muted, 0.6)
        } else {
            c.c.accent
        };
        fill(out, SIDE, top + 18.0, long, BAR, tone);
        frame(out, SIDE, top + 18.0, full, BAR, c.c.line);
        if full - long >= 28.0 {
            let mid = SIDE + (long + full) / 2.0;
            text(out, "等", mid, top + 28.0, c.c.muted, TextAlign::Center);
        }
    }
}

impl Panel for System {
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
                    "clock",
                    "時脈",
                    CLOCKS.iter().map(|n| format!("{n} %")).collect(),
                    self.clock,
                ),
                pick(
                    "batch",
                    "一次幾個人",
                    BATCHES.iter().map(u32::to_string).collect(),
                    self.batch,
                ),
                pick(
                    "stacks",
                    "HBM 幾疊",
                    STACKS.iter().map(u32::to_string).collect(),
                    self.stacks,
                ),
                pick(
                    "cool",
                    "散熱",
                    vec!["水冷".into(), "氣冷".into()],
                    usize::from(self.air),
                ),
            ],
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, w: f64) -> f64 {
        BODY + if w < WRAP { 40.0 } else { 22.0 }
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let note = if w < WRAP {
            NOTE.map(String::from).to_vec()
        } else {
            vec![NOTE.concat()]
        };
        for (i, part) in note.into_iter().enumerate() {
            let y = BODY + 10.0 + 18.0 * i as f64;
            text(&mut out, part, SIDE, y, c.c.muted, TextAlign::Left);
        }
        let stuck = self.stuck();
        let tone = match stuck {
            "容量" | "溫度" => c.x,
            _ => c.c.accent,
        };
        fill(
            &mut out,
            SIDE,
            4.0,
            w - 2.0 * SIDE,
            28.0,
            mix(c.c.bg, tone, 0.18),
        );
        let head = if stuck == "容量" {
            self.headline()
        } else {
            format!("現在卡在：{}", self.headline())
        };
        text(&mut out, head, w / 2.0, 18.0, c.c.fg, TextAlign::Center);
        let full = w - 2.0 * SIDE;
        if !self.fits() {
            let have = f64::from(STACKS[self.stacks]) * STACK_GB;
            let title = format!("模型 {MODEL} GB");
            text(&mut out, title, SIDE, 50.0, c.c.fg, TextAlign::Left);
            fill(&mut out, SIDE, 60.0, full, BAR, c.x);
            let title = format!("HBM 裝得下 {have} GB");
            text(&mut out, title, SIDE, 96.0, c.c.fg, TextAlign::Left);
            fill(&mut out, SIDE, 106.0, full * have / MODEL, BAR, c.c.accent);
            frame(&mut out, SIDE, 106.0, full, BAR, c.c.line);
            return out;
        }
        let r = self.now();
        let longest = r.step() * 1e3;
        Self::bar(w, 40.0, "搬權重", r.fetch * 1e3, longest, c, &mut out);
        Self::bar(w, 86.0, "算", r.think * 1e3, longest, c, &mut out);
        let title = format!("晶片溫度 {:.0} °C", r.degrees);
        text(&mut out, title, SIDE, 144.0, c.c.fg, TextAlign::Left);
        let x = |t: f64| SIDE + full * ((t - COLD) / (MELT - COLD)).clamp(0.0, 1.0);
        let heat = if self.throttled(&r) { c.x } else { c.c.accent };
        fill(&mut out, SIDE, 154.0, x(r.degrees) - SIDE, 12.0, heat);
        frame(&mut out, SIDE, 154.0, full, 12.0, c.c.line);
        segment(&mut out, (x(HOT), 150.0), (x(HOT), 172.0), c.x, 2.0, false);
        let limit = format!("上限 {HOT} °C");
        text(&mut out, limit, x(HOT), 183.0, c.c.muted, TextAlign::Center);
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        let before = self.numbers();
        let was = (self.clock, self.batch, self.stacks, self.air);
        match key {
            "clock" => self.clock = index(v, CLOCKS.len() - 1),
            "batch" => self.batch = index(v, BATCHES.len() - 1),
            "stacks" => self.stacks = index(v, STACKS.len() - 1),
            "cool" => self.air = index(v, 1) == 1,
            _ => {}
        }
        if was != (self.clock, self.batch, self.stacks, self.air) {
            self.last = before;
        }
    }

    fn save(&self) -> Value {
        json!({"clock": self.clock, "batch": self.batch, "stacks": self.stacks, "air": self.air})
    }

    fn load(&mut self, v: &Value) {
        self.clock = saved(v, "clock", self.clock, CLOCKS.len() - 1);
        self.batch = saved(v, "batch", self.batch, BATCHES.len() - 1);
        self.stacks = saved(v, "stacks", self.stacks, STACKS.len() - 1);
        self.air = v["air"].as_bool().unwrap_or(self.air);
        self.last = None;
    }

    fn seen(&self) -> Vec<String> {
        seen(
            format!(
                "時脈 {} %、一次 {} 人、HBM {} 疊、{}",
                CLOCKS[self.clock],
                BATCHES[self.batch],
                STACKS[self.stacks],
                if self.air { "氣冷" } else { "水冷" }
            ),
            self.parts(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    /// 規格的表：時脈 批次 疊 散熱 | 每秒幾個字 搬/算(ms) 功率 電流 路上燒掉 溫度 誰卡住 實際時脈
    const TABLE: &str = "
80 1 5 water 58 17.1/0.3 219 171 2.0 56 搬 80
100 1 5 water 58 17.1/0.3 237 172 2.1 57 搬 100
120 1 5 water 58 17.1/0.2 256 173 2.1 58 搬 120
80 16 5 water 936 17.1/5.6 304 291 5.9 60 搬 80
100 16 5 water 936 17.1/4.5 348 310 6.7 62 搬 100
120 16 5 water 936 17.1/3.7 396 328 7.5 65 搬 120
80 64 5 water 2857 17.1/22.4 466 556 21.7 68 算 80
100 64 5 water 3571 17.1/17.9 675 725 36.8 79 算 100
120 64 5 water 3744 17.1/15.0 840 824 47.6 87 溫度 120
80 1 6 water 70 14.2/0.3 241 172 2.1 57 搬 80
100 1 6 water 70 14.2/0.3 259 174 2.1 58 搬 100
120 1 6 water 70 14.2/0.2 277 175 2.1 59 搬 120
80 16 6 water 1123 14.2/5.6 342 317 7.0 62 搬 80
100 16 6 water 1123 14.2/4.5 392 339 8.1 65 搬 100
120 16 6 water 1123 14.2/3.7 445 362 9.1 67 搬 120
80 64 6 water 2857 14.2/22.4 466 556 21.7 68 算 80
100 64 6 water 3571 14.2/17.9 675 725 36.8 79 算 100
120 64 6 water 4028 14.2/15.9 840 848 50.3 87 溫度 113
80 1 8 water 94 10.7/0.3 283 175 2.2 59 搬 80
100 1 8 water 94 10.7/0.3 302 177 2.2 60 搬 100
120 1 8 water 94 10.7/0.2 321 179 2.2 61 搬 120
80 16 8 water 1498 10.7/5.6 418 369 9.5 66 搬 80
100 16 8 water 1498 10.7/4.5 479 398 11.1 69 搬 100
120 16 8 water 1498 10.7/3.7 545 428 12.8 72 搬 120
80 64 8 water 2857 10.7/22.4 466 556 21.7 68 算 80
100 64 8 water 3571 10.7/17.9 675 725 36.8 79 算 100
120 64 8 water 4028 10.7/15.9 840 848 50.3 87 溫度 113
80 1 5 air 58 17.1/0.3 219 171 2.0 48 搬 80
100 1 5 air 58 17.1/0.3 237 172 2.1 49 搬 100
120 1 5 air 58 17.1/0.2 256 173 2.1 50 搬 120
80 16 5 air 936 17.1/5.6 304 291 5.9 54 搬 80
100 16 5 air 936 17.1/4.5 348 310 6.7 58 搬 100
120 16 5 air 936 17.1/3.7 396 328 7.5 62 搬 120
80 64 5 air 2857 17.1/22.4 466 556 21.7 67 算 80
100 64 5 air 3571 17.1/17.9 675 725 36.8 84 算 100
120 64 5 air 3681 17.1/17.4 712 753 39.7 87 溫度 103
80 1 6 air 70 14.2/0.3 241 172 2.1 49 搬 80
100 1 6 air 70 14.2/0.3 259 174 2.1 51 搬 100
120 1 6 air 70 14.2/0.2 277 175 2.1 52 搬 120
80 16 6 air 1123 14.2/5.6 342 317 7.0 57 搬 80
100 16 6 air 1123 14.2/4.5 392 339 8.1 61 搬 100
120 16 6 air 1123 14.2/3.7 445 362 9.1 66 搬 120
80 64 6 air 2857 14.2/22.4 466 556 21.7 67 算 80
100 64 6 air 3571 14.2/17.9 675 725 36.8 84 算 100
120 64 6 air 3681 14.2/17.4 712 753 39.7 87 溫度 103
80 1 8 air 94 10.7/0.3 283 175 2.2 53 搬 80
100 1 8 air 94 10.7/0.3 302 177 2.2 54 搬 100
120 1 8 air 94 10.7/0.2 321 179 2.2 56 搬 120
80 16 8 air 1498 10.7/5.6 418 369 9.5 63 搬 80
100 16 8 air 1498 10.7/4.5 479 398 11.1 68 搬 100
120 16 8 air 1498 10.7/3.7 545 428 12.8 74 搬 120
80 64 8 air 2857 10.7/22.4 466 556 21.7 67 算 80
100 64 8 air 3571 10.7/17.9 675 725 36.8 84 算 100
120 64 8 air 3681 10.7/17.4 712 753 39.7 87 溫度 103
";

    fn all() -> impl Iterator<Item = System> {
        CLOCKS.iter().flat_map(|clock| {
            BATCHES.iter().flat_map(move |batch| {
                STACKS.iter().flat_map(move |stacks| {
                    ["water", "air"].into_iter().map(move |cool| {
                        System::new(&json!({
                            "clock": clock, "batch": batch, "stacks": stacks, "cool": cool
                        }))
                    })
                })
            })
        })
    }

    // mutation：功率、溫度、降時脈、誰卡住任一算錯 → 對不上規格的表
    #[test]
    fn 跟規格的表一樣() {
        let mut rows = 0;
        for row in TABLE.trim().lines() {
            let (set, want) = row.split_at(row.match_indices(' ').nth(3).unwrap().0);
            let mut part = set.split(' ');
            let mut number = || part.next().unwrap().parse::<u32>().unwrap();
            let (clock, batch, stacks) = (number(), number(), number());
            let cool = part.next().unwrap();
            let s = System::new(&json!({
                "clock": clock, "batch": batch, "stacks": stacks, "cool": cool
            }));
            let r = s.now();
            let n = s.numbers().unwrap();
            let got = format!(
                " {:.0} {:.1}/{:.1} {:.0} {:.0} {:.1} {:.0} {} {:.0}",
                n[0],
                r.fetch * 1e3,
                r.think * 1e3,
                n[2],
                n[3],
                n[4],
                r.degrees,
                s.stuck(),
                r.clock * 100.0
            );
            assert_eq!(got, want, "{set}");
            rows += 1;
        }
        assert_eq!(rows, 54);
    }

    // mutation：4 疊照樣跑 → 紅
    #[test]
    fn 四疊放不下() {
        let small: Vec<System> = all().filter(|s| s.stacks == 0).collect();
        assert_eq!(small.len(), 18);
        for s in small {
            assert_eq!((s.stuck(), s.numbers()), ("容量", None));
            assert_eq!(s.lines()[0].value, "放不下：要 70 GB，只有 64 GB");
        }
    }

    // mutation：換了不寫差多少、重開掉選擇、收了清單外的值 → 紅
    #[test]
    fn 換了寫差幾_重開接回() {
        let mut m = Math::new("system", &json!({"clock": 100, "batch": 1, "stacks": 6})).unwrap();
        assert_eq!(m.parts()[0].lines[0].value, "從 HBM 搬權重");
        assert_eq!(m.parts()[0].lines[1].value, "70 字");
        m.set("batch", 2.0);
        assert_eq!(m.parts()[0].lines[0].value, "算");
        assert_eq!(m.parts()[0].lines[1].value, "3571 字（多 3501 字）");
        m.set("clock", 2.0);
        assert_eq!(m.parts()[0].lines[0].value, "溫度，時脈自己降到 113 %");
        super::super::tests::clean(&m, 1);
        let mut again = Math::new("system", &json!({})).unwrap();
        again.load(&m.save());
        assert_eq!(again.seen()[0], "時脈 120 %、一次 64 人、HBM 6 疊、水冷");
        assert!(again.seen().contains(&m.seen()[1]));
        let odd = System::new(&json!({"clock": 90, "batch": 8, "stacks": 12, "cool": "oil"}));
        assert_eq!(odd, System::new(&json!({})));
    }

    // mutation：只降一點點時寫成原本的時脈 → 紅
    #[test]
    fn 降一點點寫到小數() {
        let s = System::new(&json!({"clock": 120, "batch": 64, "stacks": 5}));
        assert_eq!(s.headline(), "溫度，時脈自己降到 119.6 %");
    }

    // mutation：窄螢幕字出界或疊在一起 → 紅
    #[test]
    fn 字在畫面裡_不互相疊() {
        for s in all() {
            for w in [328.0, 640.0, 800.0] {
                let out = s.prims(0, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                super::super::tests::apart(&out, w, s.height(0, w));
            }
        }
    }
}
