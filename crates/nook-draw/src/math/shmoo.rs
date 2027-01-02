//! 這顆壞在哪（#1452，課 chip-job-lab-01）。六顆同一款晶片，每顆換電壓、換時脈量一遍，過了塗滿、
//! 沒過留白（shmoo plot）。毛病不一樣，圖的形狀就不一樣。看圖猜是哪一種，猜之前不講答案。
use super::inference::{index, saved, seen, BLANK};
use super::*;

const COLS: usize = 13;
const ROWS: usize = 19;
const TEMPS: [i32; 3] = [-40, 25, 85];
const TEMP_NAMES: [&str; 3] = ["−40 度", "25 度", "85 度"];
const CHIPS: [&str; 6] = ["甲", "乙", "丙", "丁", "戊", "己"];
const IDS: [&str; 6] = ["a", "b", "c", "d", "e", "f"];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Flaw {
    /// 好的
    Ok,
    /// 整顆偏慢
    Slow,
    /// 資料跑太快、提早到
    Hold,
    /// 記憶體電壓低就寫不進去
    Sram,
    /// 某個時脈把電源晃到最低
    Droop,
    /// 存著的電漏光
    Leak,
}

/// 猜的選項順序
const FLAWS: [Flaw; 6] = [
    Flaw::Ok,
    Flaw::Slow,
    Flaw::Hold,
    Flaw::Sram,
    Flaw::Droop,
    Flaw::Leak,
];
const NAMES: [&str; 6] = [
    "好的",
    "整顆偏慢",
    "資料太早到",
    "記憶體寫不進去",
    "電源被晃低",
    "電漏光",
];
const LOOKS: [&str; 6] = [
    "三個溫度都是一條斜的界線，電壓越高跑越快",
    "界線形狀跟好片一樣，整條往右下移",
    "電壓一高，不管多慢都不過，右邊一道直牆；越冷牆越靠左",
    "電壓一低，不管多慢都不過，左邊一道直牆",
    "只有 800 MHz 附近凹進去一塊，更快一點反而會過",
    "熱的時候，跑慢反而不過",
];
/// 甲到己各是哪一種
const ANSWERS: [Flaw; 6] = [
    Flaw::Sram,
    Flaw::Ok,
    Flaw::Leak,
    Flaw::Droop,
    Flaw::Slow,
    Flaw::Hold,
];

fn volts(col: usize) -> f64 {
    (60 + 5 * col) as f64 / 100.0
}

/// 由慢到快第 `row` 列的時脈（MHz）
fn mhz(row: usize) -> usize {
    200 + 100 * row
}

/// 最慢那條路（ns）
fn slowest(v: f64, c: f64) -> f64 {
    let k = c + 273.15;
    let vt = 0.38 - 0.001 * (c - 25.0);
    if v - vt < 0.02 {
        1e9
    } else {
        0.340 * (k / 298.15).powf(1.3) * v / (v - vt).powf(1.3)
    }
}

/// 800 MHz 附近電源晃最大
fn resonance(f: f64) -> f64 {
    let x = f / 800.0;
    1.0 / (1.0 + ((x - 1.0 / x) * 5.0).powi(2))
}

fn passes(flaw: Flaw, col: usize, row: usize, temp: usize) -> bool {
    let (v, f, c) = (volts(col), mhz(row) as f64, f64::from(TEMPS[temp]));
    let beat = 1000.0 / f;
    let s = if flaw == Flaw::Droop {
        slowest(v - 0.18 * resonance(f), c)
    } else {
        slowest(v, c) * if flaw == Flaw::Slow { 1.25 } else { 1.0 }
    };
    s < beat
        && !(flaw == Flaw::Hold && 0.25 * s <= 0.145)
        && !(flaw == Flaw::Sram && v < 0.80 + 0.0008 * (25.0 - c) - 1e-9)
        && !(flaw == Flaw::Leak && beat >= 100.0 * 2f64.powf((25.0 - c) / 10.0))
}

/// 過了幾格
fn count(flaw: Flaw, temp: usize) -> usize {
    (0..COLS * ROWS)
        .filter(|i| passes(flaw, i % COLS, i / COLS, temp))
        .count()
}

/// 0.90 V 最快能跑幾 MHz
fn fastest(flaw: Flaw, temp: usize) -> Option<usize> {
    let col = 6;
    (0..ROWS)
        .rev()
        .find(|&r| passes(flaw, col, r, temp))
        .map(mhz)
}

/// 最低第幾欄還有格子過
fn lowest(flaw: Flaw, temp: usize) -> Option<usize> {
    (0..COLS).find(|&c| (0..ROWS).any(|r| passes(flaw, c, r, temp)))
}

const SIDE: f64 = 10.0;
const HEAD: f64 = 30.0;
/// 左邊寫時脈的寬
const AXIS: f64 = 36.0;
const ROW_H: f64 = 15.0;
const MAX_COL: f64 = 34.0;
const TOP: f64 = HEAD + 28.0;

/// (格子左緣, 一格多寬)
fn grid(w: f64) -> (f64, f64) {
    let cell = ((w - 2.0 * SIDE - AXIS) / COLS as f64).min(MAX_COL);
    let left = (w - AXIS - cell * COLS as f64) / 2.0 + AXIS;
    (left, cell)
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Shmoo {
    chip: usize,
    temp: usize,
    /// 疊上好片的界線
    good: bool,
    /// 點到的格：(欄, 由慢到快第幾列)
    at: Option<(usize, usize)>,
    guess: Option<usize>,
    /// 猜過的晶片和有沒有猜對過
    tried: [Option<bool>; 6],
    /// 換晶片、換溫度之前的三個數字
    last: Option<[Option<usize>; 3]>,
}

impl Shmoo {
    pub(super) fn new(params: &Value) -> Self {
        let chip = params["chip"].as_str();
        let temp = params["temp"].as_i64();
        Self {
            chip: IDS.iter().position(|i| chip == Some(i)).unwrap_or(0),
            temp: TEMPS
                .iter()
                .position(|t| temp == Some(i64::from(*t)))
                .unwrap_or(1),
            good: params["good"].as_bool().unwrap_or(false),
            at: None,
            guess: None,
            tried: [None; 6],
            last: None,
        }
    }

    fn flaw(&self) -> Flaw {
        ANSWERS[self.chip]
    }

    /// [0.90 V 最快 MHz, 最低第幾欄, 過幾格]
    fn numbers(&self) -> [Option<usize>; 3] {
        let (flaw, temp) = (self.flaw(), self.temp);
        [
            fastest(flaw, temp),
            lowest(flaw, temp),
            Some(count(flaw, temp)),
        ]
    }

    fn headline(&self) -> String {
        format!(
            "{}，{}：{} 格過了 {} 格",
            CHIPS[self.chip],
            TEMP_NAMES[self.temp],
            COLS * ROWS,
            count(self.flaw(), self.temp)
        )
    }

    /// 點到的那一格（沒點是 BLANK）。沒過不寫原因
    fn picked(&self) -> String {
        let Some((col, row)) = self.at else {
            return BLANK.into();
        };
        let cell = format!("{:.2} V、{} MHz", volts(col), mhz(row));
        if passes(self.flaw(), col, row, self.temp) {
            format!("{cell}：過。一拍 {:.2} ns", 1000.0 / mhz(row) as f64)
        } else {
            format!("{cell}：沒過")
        }
    }

    fn verdict(&self) -> (String, Tone) {
        let Some(g) = self.guess else {
            return (BLANK.into(), Tone::Plain);
        };
        if FLAWS[g] == self.flaw() {
            (format!("對。{}", LOOKS[g]), Tone::Good)
        } else {
            (format!("不像。那一種的圖會：{}", LOOKS[g]), Tone::Bad)
        }
    }

    fn lines(&self) -> Vec<Line> {
        let now = self.numbers();
        let moved = |i: usize, unit: &str| {
            let Some(before) = self.last.map(|l| l[i]) else {
                return String::new();
            };
            match (before, now[i]) {
                (Some(a), Some(b)) if a == b => "（沒變）".into(),
                (Some(a), Some(b)) => {
                    let way = if b > a { "多" } else { "少" };
                    // 最低電壓記的是第幾欄
                    let d = a.abs_diff(b);
                    if i == 1 {
                        let way = if b > a { "高" } else { "低" };
                        format!("（{way} {:.2} V）", d as f64 * 0.05)
                    } else {
                        format!("（{way} {d} {unit}）")
                    }
                }
                (None, Some(_)) => "（剛才沒有）".into(),
                _ => String::new(),
            }
        };
        let none = || "沒有".to_string();
        let fast = now[0].map_or_else(none, |f| format!("{f} MHz"));
        let low = now[1].map_or_else(none, |c| format!("{:.2} V", volts(c)));
        let cells = now[2].unwrap_or(0);
        let (said, tone) = self.verdict();
        let tried: Vec<&str> = (self.tried.iter().zip(CHIPS))
            .filter_map(|(t, name)| t.map(|_| name))
            .collect();
        let right = self.tried.iter().filter(|t| **t == Some(true)).count();
        let record = if tried.is_empty() {
            BLANK.into()
        } else {
            format!("{}；對了 {right} 顆", tried.join("、"))
        };
        vec![
            line("圖", self.headline(), Tone::Plain),
            line("0.90 V 最快", fast + &moved(0, "MHz"), Tone::Plain),
            line("最低還有格子過", low + &moved(1, "V"), Tone::Plain),
            line("過了", format!("{cells} 格{}", moved(2, "格")), Tone::Plain),
            line("點到的格", self.picked(), Tone::Plain),
            line("你猜的", said, tone),
            line("猜過", record, Tone::Plain),
        ]
    }

    fn plot(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let (left, cell) = grid(w);
        let right = left + cell * COLS as f64;
        let bottom = TOP + ROW_H * ROWS as f64;
        // 第 row 列（由慢到快）的上緣
        let y = |row: usize| bottom - ROW_H * (row + 1) as f64;
        for row in 0..ROWS {
            for col in 0..COLS {
                if passes(self.flaw(), col, row, self.temp) {
                    let x = left + cell * col as f64;
                    fill(
                        out,
                        x + 1.0,
                        y(row) + 1.0,
                        cell - 2.0,
                        ROW_H - 2.0,
                        c.c.accent,
                    );
                }
            }
        }
        for col in 0..=COLS {
            let x = left + cell * col as f64;
            segment(out, (x, TOP), (x, bottom), c.c.line, 1.0, false);
        }
        for row in 0..=ROWS {
            let y = TOP + ROW_H * row as f64;
            segment(out, (left, y), (right, y), c.c.line, 1.0, false);
        }
        if self.good {
            // 好片同一個溫度的交界：一欄一段橫線，欄之間接直線
            let mut before = None;
            for col in 0..COLS {
                let high = (0..ROWS)
                    .take_while(|&r| passes(Flaw::Ok, col, r, self.temp))
                    .count();
                let at = bottom - ROW_H * high as f64;
                let x = left + cell * col as f64;
                if let Some(old) = before {
                    segment(out, (x, old), (x, at), c.c.fg, 2.5, false);
                }
                segment(out, (x, at), (x + cell, at), c.c.fg, 2.5, false);
                before = Some(at);
            }
        }
        if let Some((col, row)) = self.at {
            let x = left + cell * col as f64;
            frame_w(out, x, y(row), cell, ROW_H, c.x, 2.5);
        }
        for row in (0..ROWS).step_by(4) {
            let said = mhz(row).to_string();
            let mid = y(row) + ROW_H / 2.0;
            text(out, said, left - 4.0, mid, c.c.muted, TextAlign::Right);
        }
        for col in (0..COLS).step_by(3) {
            let said = format!("{:.2}", volts(col));
            let x = left + cell * (col as f64 + 0.5);
            text(out, said, x, bottom + 11.0, c.c.muted, TextAlign::Center);
        }
        let head = "時脈（MHz）";
        text(out, head, SIDE, HEAD + 14.0, c.c.muted, TextAlign::Left);
        if self.good {
            let key = "粗線＝好片的界線";
            let at = (w - SIDE, HEAD + 14.0);
            text(out, key, at.0, at.1, c.c.fg, TextAlign::Right);
        }
        let head = "電壓（V）";
        let mid = (left + right) / 2.0;
        text(out, head, mid, bottom + 27.0, c.c.muted, TextAlign::Center);
    }
}

impl Panel for Shmoo {
    fn parts(&self) -> Vec<Part> {
        let pick = |key: &str, label: &str, options: Vec<&str>, at| Knob::Pick {
            key: key.into(),
            label: label.into(),
            options: options.into_iter().map(str::to_string).collect(),
            at,
        };
        let (col, row) = self.at.unwrap_or((6, 6));
        let slide = |key: &str, label: &str, hi: usize, v: usize, text: String| Knob::Slide {
            key: key.into(),
            label: label.into(),
            lo: 0.0,
            hi: hi as f64,
            step: 1.0,
            v: v as f64,
            text,
        };
        let mut guesses = vec!["還沒猜"];
        guesses.extend(NAMES);
        vec![Part {
            knobs: vec![
                pick("chip", "晶片", CHIPS.to_vec(), self.chip),
                pick("temp", "溫度", TEMP_NAMES.to_vec(), self.temp),
                pick(
                    "good",
                    "好片的界線",
                    vec!["不疊", "疊上"],
                    usize::from(self.good),
                ),
                slide(
                    "v",
                    "看哪個電壓",
                    COLS - 1,
                    col,
                    format!("{:.2} V", volts(col)),
                ),
                slide(
                    "f",
                    "看哪個時脈",
                    ROWS - 1,
                    row,
                    format!("{} MHz", mhz(row)),
                ),
                pick("guess", "我猜是", guesses, self.guess.map_or(0, |g| g + 1)),
            ],
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, _: f64) -> f64 {
        TOP + ROW_H * ROWS as f64 + 40.0
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let tone = mix(c.c.bg, c.c.accent, 0.18);
        fill(&mut out, SIDE, 2.0, w - 2.0 * SIDE, HEAD, tone);
        let y = 2.0 + HEAD / 2.0;
        text(
            &mut out,
            self.headline(),
            w / 2.0,
            y,
            c.c.fg,
            TextAlign::Center,
        );
        self.plot(w, c, &mut out);
        out
    }

    fn tap(&mut self, _: usize, w: f64, x: f64, y: f64) {
        let (left, cell) = grid(w);
        let col = (x - left) / cell;
        let down = (y - TOP) / ROW_H;
        if col >= 0.0 && col < COLS as f64 && down >= 0.0 && down < ROWS as f64 {
            self.at = Some((col as usize, ROWS - 1 - down as usize));
        }
    }

    fn set(&mut self, key: &str, v: f64) {
        let before = self.numbers();
        let was = (self.chip, self.temp);
        let (col, row) = self.at.unwrap_or((6, 6));
        match key {
            "chip" => self.chip = index(v, CHIPS.len() - 1),
            "temp" => self.temp = index(v, TEMPS.len() - 1),
            "good" => self.good = index(v, 1) == 1,
            "v" => self.at = Some((index(v, COLS - 1), row)),
            "f" => self.at = Some((col, index(v, ROWS - 1))),
            "guess" => {
                self.guess = index(v, FLAWS.len()).checked_sub(1);
                if let Some(g) = self.guess {
                    let right = FLAWS[g] == self.flaw();
                    let tried = &mut self.tried[self.chip];
                    *tried = Some(right || *tried == Some(true));
                }
            }
            _ => {}
        }
        if was != (self.chip, self.temp) {
            self.last = Some(before);
        }
        if was.0 != self.chip {
            self.guess = None;
        }
    }

    fn save(&self) -> Value {
        json!({"chip": self.chip, "temp": self.temp, "good": self.good})
    }

    fn load(&mut self, v: &Value) {
        self.chip = saved(v, "chip", self.chip, CHIPS.len() - 1);
        self.temp = saved(v, "temp", self.temp, TEMPS.len() - 1);
        self.good = v["good"].as_bool().unwrap_or(self.good);
        (self.at, self.guess, self.last) = (None, None, None);
    }

    fn seen(&self) -> Vec<String> {
        seen(
            format!("晶片{}、{}", CHIPS[self.chip], TEMP_NAMES[self.temp]),
            self.parts(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    // mutation：某一種毛病的算法錯、溫度或電壓算錯 → 對不上規格的表
    #[test]
    fn 跟規格的表一樣() {
        let want = [
            (Flaw::Sram, [124, 125, 112], [1600, 1300, 1200]),
            (Flaw::Ok, [177, 154, 142], [1600, 1300, 1200]),
            (Flaw::Leak, [177, 154, 77], [1600, 1300, 1200]),
            (Flaw::Droop, [169, 147, 132], [1600, 1300, 1200]),
            (Flaw::Slow, [142, 121, 109], [1200, 1100, 1000]),
            (Flaw::Hold, [68, 104, 142], [1600, 1300, 1200]),
        ];
        for (i, (flaw, cells, fast)) in want.into_iter().enumerate() {
            assert_eq!(ANSWERS[i], flaw);
            assert_eq!([0, 1, 2].map(|t| count(flaw, t)), cells, "{flaw:?}");
            let got = [0, 1, 2].map(|t| fastest(flaw, t));
            assert_eq!(got, fast.map(Some), "{flaw:?}");
        }
        let droop: Vec<String> = (0..ROWS)
            .rev()
            .map(|r| {
                (0..COLS)
                    .map(|c| {
                        if passes(Flaw::Droop, c, r, 1) {
                            '#'
                        } else {
                            '.'
                        }
                    })
                    .collect()
            })
            .collect();
        assert_eq!(
            droop,
            [
                ".............",
                ".............",
                "...........##",
                "..........###",
                ".........####",
                "........#####",
                ".......######",
                "......#######",
                ".....########",
                "....#########",
                "...##########",
                "....#########",
                ".....########",
                "..###########",
                "#############",
                "#############",
                "#############",
                "#############",
                "#############",
            ]
        );
    }

    // mutation：猜之前講出答案、猜錯講出真的是哪種、換一顆沒清掉、重開接回猜的 → 紅
    #[test]
    fn 猜之前不講答案() {
        let mut m = Math::new("shmoo", &json!({})).unwrap();
        let said = |m: &Math| format!("{:?}{:?}", m.seen(), m.parts()[0].lines);
        assert!(LOOKS.iter().all(|l| !said(&m).contains(l)));
        assert!(NAMES.iter().all(|n| !format!("{:?}", m.seen()).contains(n)));
        m.set("guess", 1.0);
        assert!(said(&m).contains(&format!("不像。那一種的圖會：{}", LOOKS[0])));
        assert!(!said(&m).contains(LOOKS[3]));
        m.set("guess", 4.0);
        assert!(said(&m).contains(&format!("對。{}", LOOKS[3])));
        assert!(said(&m).contains("甲；對了 1 顆"));
        m.set("chip", 1.0);
        assert!(!said(&m).contains("對。"));
        assert!(said(&m).contains("154 格（多 29 格）"));
    }

    // mutation：點格算錯、沒過卻寫原因、收了清單外的值、重開掉選擇 → 紅
    #[test]
    fn 點一格_重開接回() {
        let mut s = Shmoo::new(&json!({"chip": "d", "temp": 25, "good": true}));
        let (left, cell) = grid(328.0);
        s.tap(
            0,
            328.0,
            left + cell * 6.5,
            TOP + ROW_H * (ROWS as f64 - 11.5),
        );
        assert_eq!(s.picked(), "0.90 V、1300 MHz：過。一拍 0.77 ns");
        s.set("f", 18.0);
        assert_eq!(s.picked(), "0.90 V、2000 MHz：沒過");
        let mut again = Shmoo::new(&json!({}));
        again.load(&s.save());
        assert_eq!((again.chip, again.temp, again.good), (3, 1, true));
        let odd = Shmoo::new(&json!({"chip": "g", "temp": 30, "good": 1}));
        assert_eq!(odd, Shmoo::new(&json!({})));
        let m = Math::new("shmoo", &json!({})).unwrap();
        super::super::tests::clean(&m, 1);
    }

    // mutation：窄螢幕字出界或疊在一起 → 紅
    #[test]
    fn 字在畫面裡_不互相疊() {
        for chip in IDS {
            for temp in TEMPS {
                let mut s = Shmoo::new(&json!({"chip": chip, "temp": temp, "good": true}));
                s.at = Some((0, 0));
                for w in [328.0, 640.0, 800.0] {
                    let out = s.prims(0, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                    super::super::tests::apart(&out, w, s.height(0, w));
                }
            }
        }
    }
}
