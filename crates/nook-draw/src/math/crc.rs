//! 弄壞幾個位元，看抓不抓得到（#1452，課 chip-net-mac-01）：10 格資料多帶 4 格，收的人除一次 10011，
//! 點哪一格就弄壞哪一格，除法一步一步走。
use super::inference::{index, press, saved, seen, slide, BLANK};
use super::*;

/// 除數 x⁴ + x + 1
const DIVISOR: u32 = 0b10011;
const DATA: usize = 10;
const BITS: usize = 14;
/// 線上原本的 14 格，第 0 格是最高位
const SENT: u32 = 0b11_0101_1011_1110;

const SIDE: f64 = 4.0;
/// 左邊寫第幾步的寬
const LABEL: f64 = 36.0;
const CELL: f64 = 32.0;
const TOP: f64 = 44.0;
const LINE: f64 = 36.0;
const ROWS: f64 = TOP + LINE + 30.0;
const ROW: f64 = 24.0;
const HEIGHT: f64 = ROWS + (DATA + 1) as f64 * ROW + 24.0;

fn bit(v: u32, i: usize) -> u32 {
    (v >> (BITS - 1 - i)) & 1
}

/// 除到第 `steps` 格（0 起的前幾格）之後剩下的樣子
fn divide(mut v: u32, steps: usize) -> u32 {
    for i in 0..steps.min(DATA) {
        if bit(v, i) == 1 {
            v ^= DIVISOR << (BITS - 5 - i);
        }
    }
    v
}

fn remainder(v: u32) -> u32 {
    divide(v, DATA) & 0b1111
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Crc {
    /// 弄壞哪幾格：第 i 格是第 BITS−1−i 個位元，跟 `SENT` 一樣排
    flips: u32,
    /// 「弄壞／修好」按的是哪一格
    at: usize,
    step: usize,
    playing: bool,
}

fn mask(i: usize) -> u32 {
    1 << (BITS - 1 - i)
}

impl Crc {
    pub(super) fn new(params: &Value) -> Self {
        let flips = (params["flip"].as_array().into_iter().flatten())
            .filter_map(Value::as_u64)
            .filter(|&i| i < BITS as u64)
            .fold(0, |m, i| m | mask(i as usize));
        Self {
            flips,
            at: 0,
            step: 0,
            playing: false,
        }
    }

    fn flipped(&self) -> Vec<usize> {
        (0..BITS).filter(|&i| self.flips & mask(i) != 0).collect()
    }

    fn got(&self) -> u32 {
        SENT ^ self.flips
    }

    fn result(&self) -> (String, Tone) {
        let left = remainder(self.got());
        let broken = self.flips.count_ones();
        match (left, broken) {
            (0, 0) => ("餘 0000，當作是對的".into(), Tone::Good),
            (0, n) => (format!("餘 0000：有 {n} 個壞了，可是沒抓到"), Tone::Bad),
            (r, _) => (format!("餘 {r:04b}，壞了，丟掉"), Tone::Plain),
        }
    }

    fn lines(&self) -> Vec<Line> {
        let i = self.at;
        let state = if self.flips & mask(i) != 0 {
            "有弄壞"
        } else {
            "沒弄壞"
        };
        let broken = match self.flipped() {
            f if f.is_empty() => BLANK.to_string(),
            f => {
                let list: Vec<String> = f.iter().map(usize::to_string).collect();
                format!("第 {} 格（{} 個）", list.join("、"), f.len())
            }
        };
        let (result, tone) = self.result();
        vec![
            line(
                "選的這格",
                format!("第 {i} 格，現在是 {}，{state}", bit(self.got(), i)),
                Tone::Plain,
            ),
            line("弄壞了", broken, Tone::Plain),
            line("除到第幾步", format!("{}／{DATA}", self.step), Tone::Plain),
            line("結果", result, tone),
        ]
    }

    fn cell(w: f64) -> f64 {
        ((w - 2.0 * SIDE - LABEL) / BITS as f64).min(CELL)
    }

    fn row(&self, out: &mut Vec<Prim>, w: f64, c: &WaveColors, v: u32, y: f64, h: f64) {
        let side = Self::cell(w);
        for i in 0..BITS {
            let x = SIDE + LABEL + side * i as f64;
            let tone = if i < DATA { c.c.accent } else { c.z };
            fill(out, x, y, side - 1.0, h, mix(c.c.bg, tone, 0.2));
            text(
                out,
                bit(v, i).to_string(),
                x + side / 2.0,
                y + h / 2.0,
                c.c.fg,
                TextAlign::Center,
            );
        }
    }
}

impl Panel for Crc {
    fn parts(&self) -> Vec<Part> {
        let mend = if self.flips & mask(self.at) != 0 {
            "修好"
        } else {
            "弄壞"
        };
        vec![Part {
            knobs: vec![
                slide("at", "選第幾格", 0, BITS - 1, self.at),
                press("flip", &format!("{mend}第 {} 格", self.at)),
                press("one", "壞 1 個"),
                press("run", "連續壞 4 個"),
                press("miss", "剛好抓不到"),
                press("prev", "上一步"),
                press("next", "下一步"),
                press("play", if self.playing { "停" } else { "播放" }),
                press("all", "一次看完"),
                press("clear", "全部重來"),
            ],
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, _: f64) -> f64 {
        HEIGHT
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let side = Self::cell(w);
        let left = SIDE + LABEL;
        let x = |i: usize| left + side * i as f64;
        text(
            &mut out,
            "資料 10 格",
            left,
            12.0,
            c.c.accent,
            TextAlign::Left,
        );
        text(&mut out, "多帶 4 格", x(BITS), 12.0, c.z, TextAlign::Right);
        text(
            &mut out,
            "點一格弄壞它",
            left,
            30.0,
            c.c.muted,
            TextAlign::Left,
        );
        self.row(&mut out, w, c, self.got(), TOP, LINE);
        text(
            &mut out,
            "線上",
            SIDE,
            TOP + LINE / 2.0,
            c.c.fg,
            TextAlign::Left,
        );
        for i in 0..BITS {
            if self.flips & mask(i) != 0 {
                frame_w(&mut out, x(i), TOP, side - 1.0, LINE, c.c.fg, 2.5);
            }
        }
        // 鍵盤、按鈕現在指著的那格
        fill(
            &mut out,
            x(self.at),
            TOP + LINE + 2.0,
            side - 1.0,
            3.0,
            c.c.fg,
        );
        text(
            &mut out,
            "除數 1 0 0 1 1：對齊了就互斥或",
            SIDE,
            ROWS - 12.0,
            c.c.muted,
            TextAlign::Left,
        );
        for s in 1..=self.step {
            let y = ROWS + (s - 1) as f64 * ROW;
            let before = divide(self.got(), s - 1);
            let used = bit(before, s - 1) == 1;
            self.row(&mut out, w, c, divide(self.got(), s), y, ROW - 3.0);
            let color = if used { c.c.fg } else { c.c.muted };
            let name = if used {
                format!("{s} 除")
            } else {
                format!("{s} 跳")
            };
            text(
                &mut out,
                name,
                SIDE,
                y + (ROW - 3.0) / 2.0,
                color,
                TextAlign::Left,
            );
            let (from, wide) = (x(s - 1), side * 5.0 - 1.0);
            if used {
                frame_w(&mut out, from, y, wide, ROW - 3.0, c.c.fg, 2.0);
            } else {
                frame(&mut out, from, y, wide, ROW - 3.0, c.c.line);
            }
        }
        let foot = ROWS + DATA as f64 * ROW + 10.0;
        if self.step == DATA {
            let left4 = x(DATA);
            frame_w(
                &mut out,
                left4,
                foot - 10.0,
                side * 4.0 - 1.0,
                20.0,
                c.c.fg,
                2.0,
            );
            for i in DATA..BITS {
                let v = bit(divide(self.got(), DATA), i).to_string();
                text(
                    &mut out,
                    v,
                    x(i) + side / 2.0,
                    foot,
                    c.c.fg,
                    TextAlign::Center,
                );
            }
            text(
                &mut out,
                "剩下的 4 格",
                left4 - 6.0,
                foot,
                c.c.fg,
                TextAlign::Right,
            );
        }
        text(
            &mut out,
            self.result().0,
            SIDE,
            foot + ROW,
            c.c.fg,
            TextAlign::Left,
        );
        out
    }

    fn tap(&mut self, _: usize, w: f64, x: f64, y: f64) {
        let side = Self::cell(w);
        let i = ((x - SIDE - LABEL) / side).floor();
        if (TOP..=TOP + LINE).contains(&y) && (0.0..BITS as f64).contains(&i) {
            self.at = i as usize;
            self.flips ^= mask(self.at);
        }
    }

    fn playing(&self) -> bool {
        self.playing
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "at" => self.at = index(v, BITS - 1),
            "flip" => self.flips ^= mask(self.at),
            "one" => self.flips = mask(5),
            "run" => self.flips = mask(4) | mask(5) | mask(6) | mask(7),
            "miss" => self.flips = mask(3) | mask(6) | mask(7),
            "clear" => (self.flips, self.step, self.playing) = (0, 0, false),
            "all" => (self.step, self.playing) = (DATA, false),
            "prev" => {
                self.playing = false;
                self.step = self.step.saturating_sub(1);
            }
            "next" => {
                self.playing = false;
                self.step = (self.step + 1).min(DATA);
            }
            "play" => {
                self.playing = !self.playing;
                if self.playing && self.step == DATA {
                    self.step = 0;
                }
            }
            "pause" => self.playing = false,
            "tick" if self.playing => {
                self.step = (self.step + 1).min(DATA);
                self.playing = self.step < DATA;
            }
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"flip": self.flipped(), "at": self.at, "step": self.step})
    }

    fn load(&mut self, v: &Value) {
        if v["flip"].is_array() {
            self.flips = Self::new(v).flips;
        }
        self.at = saved(v, "at", self.at, BITS - 1);
        self.step = saved(v, "step", 0, DATA);
    }

    fn seen(&self) -> Vec<String> {
        let broken = self.flips.count_ones();
        seen(format!("壞了 {broken} 個"), self.parts())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    // mutation：除法寫錯 → 多帶的不是 1110，或規格表的沒抓到數目不對
    #[test]
    fn 跟規格的表一樣() {
        assert_eq!(remainder(SENT), 0);
        assert_eq!(remainder(SENT & !0b1111), SENT & 0b1111);
        assert_eq!(format!("{SENT:014b}"), "11010110111110");
        let all = 0..1u32 << BITS;
        for (broken, many, missed) in [(1, 14, 0), (2, 91, 0), (3, 364, 28), (4, 1001, 77)] {
            let of: Vec<u32> = all.clone().filter(|m| m.count_ones() == broken).collect();
            assert_eq!(of.len(), many);
            let got = of.iter().filter(|&&m| remainder(SENT ^ m) == 0).count();
            assert_eq!(got, missed, "壞 {broken} 個");
        }
        // 一串：頭尾兩格的距離
        let span = |m: u32| 32 - m.leading_zeros() - m.trailing_zeros();
        for (from, to, many, missed) in [(2, 4, 81, 0), (5, 5, 80, 10), (6, 6, 144, 9)] {
            let of: Vec<u32> = (all.clone().skip(1))
                .filter(|&m| (from..=to).contains(&span(m)))
                .collect();
            assert_eq!(of.len(), many);
            let got = of.iter().filter(|&&m| remainder(SENT ^ m) == 0).count();
            assert_eq!(got, missed, "一串 {from}–{to}");
        }
    }

    // mutation：三顆快捷、點格子、結果那行寫錯 → 紅
    #[test]
    fn 快捷和點格子() {
        let mut m = Math::new("crc", &json!({"flip": []})).unwrap();
        let result = |m: &Math| m.parts()[0].lines[3].value.clone();
        assert_eq!(result(&m), "餘 0000，當作是對的");
        for key in ["one", "run"] {
            m.set(key, 0.0);
            assert!(result(&m).ends_with("壞了，丟掉"), "{key} {}", result(&m));
        }
        m.set("miss", 0.0);
        assert_eq!(result(&m), "餘 0000：有 3 個壞了，可是沒抓到");
        assert_eq!(m.parts()[0].lines[1].value, "第 3、6、7 格（3 個）");
        m.set("clear", 0.0);
        let w = 328.0;
        let side = Crc::cell(w);
        assert!(side >= 20.0, "{side}");
        m.tap(0, w, SIDE + LABEL + side * 13.5, TOP + 5.0);
        assert_eq!(m.parts()[0].lines[1].value, "第 13 格（1 個）");
        m.set("flip", 0.0);
        assert_eq!(m.parts()[0].lines[1].value, BLANK);
    }

    // mutation：播完不停、重開掉弄壞的格 → 紅
    #[test]
    fn 播到最後就停_重開接回() {
        let mut m = Math::new("crc", &json!({"flip": [0, 13]})).unwrap();
        m.set("play", 0.0);
        for _ in 0..DATA {
            assert!(m.playing());
            m.set("tick", 0.0);
        }
        assert!(!m.playing());
        assert_eq!(m.parts()[0].lines[2].value, "10／10");
        m.set("at", 4.0);
        super::super::tests::clean(&m, 1);
        let mut again = Math::new("crc", &json!({})).unwrap();
        again.load(&m.save());
        assert_eq!(again, m);
    }

    // mutation：窄螢幕字出界或疊在一起 → 紅
    #[test]
    fn 字在畫面裡_不互相疊() {
        let mut c = Crc::new(&json!({"flip": [3, 6, 7]}));
        c.step = DATA;
        for w in [328.0, 800.0] {
            let out = c.prims(0, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
            super::super::tests::apart(&out, w, HEIGHT);
        }
    }
}
