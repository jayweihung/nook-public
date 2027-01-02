//! 點、回音、保護段（#1452，課 chip-rf-mod-01）：64 條載波一起送，每條放一個點。看雜訊讓點散開、
//! 點放得越密越容易讀錯；回音在保護段裡只讓某幾條變弱，超出保護段就弄髒全部，那時訊號再大也沒用。
//! 全部用式子算，不跑 FFT。
use super::inference::{index, saved, seen};
use super::*;
use std::f64::consts::{SQRT_2, TAU};

const POINTS: [u32; 3] = [4, 16, 64];
const SNRS: [u32; 4] = [10, 16, 22, 28];
/// 回音晚幾格（一格 50 ns、15 公尺）
const ECHOES: [u32; 3] = [0, 8, 24];
const CARRIERS: usize = 64;
/// 保護段的格數
const GUARD: u32 = 16;
/// 回音的大小（直達的幾倍）
const ECHO_SIZE: f64 = 0.5;
/// 每條載波在點圖上畫幾次
const COPIES: usize = 3;

const SIDE: f64 = 10.0;
/// 比這窄，點圖和直條上下放
const NARROW: f64 = 640.0;
const HEAD: f64 = 44.0;
const SQUARE: f64 = 280.0;
const BARS: f64 = 230.0;
/// 直條圖的直軸（dB）
const LOW: f64 = -30.0;
const HIGH: f64 = 5.0;

/// 互補誤差函數，相對誤差 1.2e-7 以內（Numerical Recipes 的 erfcc）
fn erfc(x: f64) -> f64 {
    let z = x.abs();
    let t = 1.0 / (1.0 + 0.5 * z);
    let poly = [
        -1.265_512_23,
        1.000_023_68,
        0.374_091_96,
        0.096_784_18,
        -0.186_288_06,
        0.278_868_07,
        -1.135_203_98,
        1.488_515_87,
        -0.822_152_23,
        0.170_872_77,
    ]
    .iter()
    .rev()
    .fold(0.0, |acc, c| acc * t + c);
    let y = t * (-z * z + poly).exp();
    if x >= 0.0 {
        y
    } else {
        2.0 - y
    }
}

/// 固定種子的亂數（xorshift64*），回 (0, 1]
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        let bits = self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11;
        (bits as f64 + 1.0) / (1u64 << 53) as f64
    }

    /// 兩個互相獨立的標準高斯亂數
    fn gauss(&mut self) -> (f64, f64) {
        let r = (-2.0 * self.next().ln()).sqrt();
        let a = TAU * self.next();
        (r * a.cos(), r * a.sin())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Ofdm {
    points: usize,
    snr: usize,
    echo: usize,
    guard: bool,
    /// 換之前的三個數字
    last: Option<[f64; 3]>,
}

/// 點圖上一個小點：送的位置、收到的位置（都是平均功率 1 的座標）、有沒有讀錯
struct Dot {
    sent: (f64, f64),
    got: (f64, f64),
    wrong: bool,
}

impl Ofdm {
    pub(super) fn new(params: &Value) -> Self {
        let pick = |key: &str, list: &[u32], default: usize| {
            let v = params[key].as_u64();
            list.iter()
                .position(|n| v == Some(u64::from(*n)))
                .unwrap_or(default)
        };
        Self {
            points: pick("points", &POINTS, 1),
            snr: pick("snr", &SNRS, 2),
            echo: pick("echo", &ECHOES, 1),
            guard: params["guard"].as_str() != Some("off"),
            last: None,
        }
    }

    fn guard_len(&self) -> u32 {
        if self.guard {
            GUARD
        } else {
            0
        }
    }

    fn echo_size(&self) -> f64 {
        if ECHOES[self.echo] > 0 {
            ECHO_SIZE
        } else {
            0.0
        }
    }

    /// 回音露出保護段的部分占一段符號的幾成
    fn leak(&self) -> f64 {
        f64::from(ECHOES[self.echo].saturating_sub(self.guard_len())) / CARRIERS as f64
    }

    /// 回音弄髒的量和雜訊（相對直達訊號）
    fn dirt(&self) -> (f64, f64) {
        let (a, r) = (self.echo_size(), self.leak());
        (
            a * a * (2.0 * r - r * r),
            10f64.powf(-f64::from(SNRS[self.snr]) / 10.0),
        )
    }

    /// 第 k 條載波的 |H|²
    fn strength(&self, k: usize) -> f64 {
        let back = self.echo_size() * (1.0 - self.leak());
        let turn = TAU * (k as f64 * f64::from(ECHOES[self.echo])) / CARRIERS as f64;
        1.0 + 2.0 * back * turn.cos() + back * back
    }

    /// 第 k 條的訊號比（雜訊＋弄髒）
    fn ratio(&self, k: usize) -> f64 {
        let (mess, noise) = self.dirt();
        self.strength(k) / (noise + mess)
    }

    /// 一萬個位元讀錯幾個
    fn errors(&self) -> f64 {
        let m = f64::from(POINTS[self.points]);
        let bits = m.log2();
        let sum: f64 = (0..CARRIERS)
            .map(|k| {
                let q = erfc((3.0 * self.ratio(k) / (m - 1.0)).sqrt() / SQRT_2) / 2.0;
                4.0 / bits * (1.0 - 1.0 / m.sqrt()) * q
            })
            .sum();
        sum / CARRIERS as f64 * 1e4
    }

    /// 最弱那條的訊號比（dB）
    fn weakest(&self) -> f64 {
        let least = (0..CARRIERS)
            .map(|k| self.ratio(k))
            .fold(f64::MAX, f64::min);
        10.0 * least.log10()
    }

    /// 每秒幾百萬位元
    fn rate(&self) -> f64 {
        let bits = f64::from(POINTS[self.points]).log2();
        CARRIERS as f64 * bits / (f64::from(CARRIERS as u32 + self.guard_len()) * 0.05)
    }

    fn stuck(&self) -> &'static str {
        let (mess, noise) = self.dirt();
        if self.errors() < 10.0 {
            "讀得出來"
        } else if mess > noise {
            "回音"
        } else {
            "雜訊"
        }
    }

    /// 最上面那句，拆成窄畫面放得下的段落
    fn headline(&self) -> Vec<&'static str> {
        match self.stuck() {
            "讀得出來" => vec!["讀得出來"],
            "雜訊" => vec!["現在卡在：雜訊"],
            _ if self.guard => vec!["現在卡在：回音超出保護段，", "訊號再大也沒用"],
            _ => vec!["現在卡在：回音沒有保護段擋"],
        }
    }

    fn numbers(&self) -> [f64; 3] {
        [self.rate(), self.errors(), self.weakest()]
    }

    fn errors_text(v: f64) -> String {
        if v < 0.05 {
            "不到 0.1 個".into()
        } else {
            format!("{v:.1} 個")
        }
    }

    fn lines(&self) -> Vec<Line> {
        let now = self.numbers();
        let tone = if self.stuck() == "讀得出來" {
            Tone::Good
        } else {
            Tone::Bad
        };
        let said = self.headline().concat();
        let said = said.strip_prefix("現在卡在：").unwrap_or(&said).to_string();
        let mut out = vec![line("卡在哪", said, tone)];
        for (i, (label, unit, digits)) in [
            ("每秒", "百萬位元", 0),
            ("一萬個位元錯", "個", 1),
            ("最弱那條高", "dB", 1),
        ]
        .into_iter()
        .enumerate()
        {
            let value = if i == 1 {
                Self::errors_text(now[i])
            } else {
                format!("{:.digits$} {unit}", now[i])
            };
            let moved = self.last.map_or(String::new(), |l| {
                let d = now[i] - l[i];
                if d.abs() < 0.5 / 10f64.powi(digits as i32) {
                    "（沒變）".into()
                } else {
                    let way = if d > 0.0 { "多" } else { "少" };
                    format!("（{way} {:.digits$} {unit}）", d.abs())
                }
            });
            out.push(line(label, format!("{value}{moved}"), Tone::Plain));
        }
        out
    }

    /// 點圖上的小點。亂數的種子固定：換控制只是同一批亂數放大縮小
    fn dots(&self) -> Vec<Dot> {
        let m = POINTS[self.points] as usize;
        let side = f64::from(POINTS[self.points]).sqrt() as usize;
        let half = (3.0 / (2.0 * (m as f64 - 1.0))).sqrt();
        let level = |i: usize| (2.0 * i as f64 - (side as f64 - 1.0)) * half;
        let nearest = |v: f64| {
            let i = ((v / half + side as f64 - 1.0) / 2.0).round();
            i.clamp(0.0, side as f64 - 1.0) as usize
        };
        let mut dice = Dice(0x9E37_79B9_7F4A_7C15);
        (0..CARRIERS * COPIES)
            .map(|n| {
                let (col, row) = (n % m % side, n % m / side);
                let spread = (1.0 / (2.0 * self.ratio(n % CARRIERS))).sqrt();
                let (x, y) = dice.gauss();
                let sent = (level(col), level(row));
                let got = (sent.0 + x * spread, sent.1 + y * spread);
                Dot {
                    sent,
                    got,
                    wrong: nearest(got.0) != col || nearest(got.1) != row,
                }
            })
            .collect()
    }

    fn square(&self, left: f64, top: f64, size: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let dots = self.dots();
        let wrong = dots.iter().filter(|d| d.wrong).count();
        let title = format!("收到的 {} 個點，紅的讀錯：{wrong}", dots.len());
        text(out, title, left, top + 8.0, c.c.fg, TextAlign::Left);
        let top = top + 22.0;
        let side = f64::from(POINTS[self.points]).sqrt();
        let half = (3.0 / (2.0 * (f64::from(POINTS[self.points]) - 1.0))).sqrt();
        let reach = side * half * 1.2;
        let at = |(x, y): (f64, f64)| {
            let put = |v: f64| (v.clamp(-reach, reach) + reach) / (2.0 * reach) * size;
            (left + put(x), top + size - put(y))
        };
        frame(out, left, top, size, size, c.c.line);
        // 判的界線：兩點中間
        for i in 1..side as usize {
            let v = (2.0 * i as f64 - side) * half;
            let faint = mix(c.c.bg, c.c.line, 0.9);
            segment(out, at((v, -reach)), at((v, reach)), faint, 1.0, false);
            segment(out, at((-reach, v)), at((reach, v)), faint, 1.0, false);
        }
        // 讀對的用灰、讀錯的紅而且大一點：有的主題強調色跟紅很像
        let right = mix(c.c.bg, c.c.fg, 0.5);
        for d in &dots {
            let (x, y) = at(d.got);
            let (r, color) = if d.wrong { (3.0, c.x) } else { (2.0, right) };
            dot_at(out, x, y, r, color);
        }
        for d in dots.iter().take(POINTS[self.points] as usize) {
            let (x, y) = at(d.sent);
            segment(out, (x - 4.0, y), (x + 4.0, y), c.c.fg, 1.5, false);
            segment(out, (x, y - 4.0), (x, y + 4.0), c.c.fg, 1.5, false);
        }
    }

    fn bars(&self, left: f64, top: f64, wide: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        text(
            out,
            "每條載波的強度（dB）",
            left,
            top + 8.0,
            c.c.fg,
            TextAlign::Left,
        );
        let (x0, head, foot) = (left + 32.0, top + 26.0, top + BARS - 44.0);
        let y = |db: f64| foot - (foot - head) * (db.clamp(LOW, HIGH) - LOW) / (HIGH - LOW);
        for tick in [0.0, -10.0, -20.0, -30.0] {
            let name = num(tick, 0).replace('-', "−");
            text(out, name, x0 - 4.0, y(tick), c.c.muted, TextAlign::Right);
        }
        let step = (left + wide - x0) / CARRIERS as f64;
        for k in 0..CARRIERS {
            let high = y(10.0 * self.strength(k).log10());
            let x = x0 + step * k as f64;
            fill(out, x, high, (step - 1.0).max(1.0), foot - high, c.c.accent);
        }
        let (mess, noise) = self.dirt();
        let floor = y(10.0 * (mess + noise).log10());
        segment(out, (x0, floor), (left + wide, floor), c.c.fg, 2.0, false);
        for (i, part) in ["橫線：雜訊加上回音弄髒的量", "直條高出橫線越多越好"]
            .into_iter()
            .enumerate()
        {
            let at = foot + 14.0 + 18.0 * i as f64;
            text(out, part, left, at, c.c.muted, TextAlign::Left);
        }
    }

    /// (點圖邊長, 直條圖的左上角和寬)
    fn layout(w: f64) -> (f64, (f64, f64), f64) {
        let full = w - 2.0 * SIDE;
        if w < NARROW {
            let size = full.min(SQUARE);
            (size, (SIDE, HEAD + 14.0 + 22.0 + size + 16.0), full)
        } else {
            let left = SIDE + SQUARE + 24.0;
            (SQUARE, (left, HEAD + 14.0), w - SIDE - left)
        }
    }
}

impl Panel for Ofdm {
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
                    "points",
                    "幾個點",
                    POINTS.iter().map(u32::to_string).collect(),
                    self.points,
                ),
                pick(
                    "snr",
                    "訊號比雜訊高（dB）",
                    SNRS.iter().map(u32::to_string).collect(),
                    self.snr,
                ),
                pick(
                    "echo",
                    "回音多走",
                    vec!["沒有".into(), "120 公尺".into(), "360 公尺".into()],
                    self.echo,
                ),
                pick(
                    "guard",
                    "保護段",
                    vec!["開".into(), "關".into()],
                    usize::from(!self.guard),
                ),
            ],
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, w: f64) -> f64 {
        let (size, (_, top), _) = Self::layout(w);
        if w < NARROW {
            top + BARS
        } else {
            HEAD + 14.0 + 22.0 + size + 10.0
        }
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let tone = if self.stuck() == "讀得出來" {
            c.c.accent
        } else {
            c.x
        };
        fill(
            &mut out,
            SIDE,
            4.0,
            w - 2.0 * SIDE,
            HEAD - 4.0,
            mix(c.c.bg, tone, 0.18),
        );
        let mut said = self.headline();
        let joined = said.concat();
        if w >= NARROW {
            said = vec![&joined];
        }
        let first = 4.0 + (HEAD - 4.0) / 2.0 - 9.0 * (said.len() as f64 - 1.0);
        for (i, part) in said.iter().enumerate() {
            let y = first + 18.0 * i as f64;
            text(&mut out, *part, w / 2.0, y, c.c.fg, TextAlign::Center);
        }
        let (size, (left, top), wide) = Self::layout(w);
        let square_left = if w < NARROW { (w - size) / 2.0 } else { SIDE };
        self.square(square_left, HEAD + 14.0, size, c, &mut out);
        self.bars(left, top, wide, c, &mut out);
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        let before = self.numbers();
        let was = (self.points, self.snr, self.echo, self.guard);
        match key {
            "points" => self.points = index(v, POINTS.len() - 1),
            "snr" => self.snr = index(v, SNRS.len() - 1),
            "echo" => self.echo = index(v, ECHOES.len() - 1),
            "guard" => self.guard = index(v, 1) == 0,
            _ => {}
        }
        if was != (self.points, self.snr, self.echo, self.guard) {
            self.last = Some(before);
        }
    }

    fn save(&self) -> Value {
        json!({"points": self.points, "snr": self.snr, "echo": self.echo, "guard": self.guard})
    }

    fn load(&mut self, v: &Value) {
        self.points = saved(v, "points", self.points, POINTS.len() - 1);
        self.snr = saved(v, "snr", self.snr, SNRS.len() - 1);
        self.echo = saved(v, "echo", self.echo, ECHOES.len() - 1);
        self.guard = v["guard"].as_bool().unwrap_or(self.guard);
        self.last = None;
    }

    fn seen(&self) -> Vec<String> {
        let echo = ["沒有回音", "回音多走 120 公尺", "回音多走 360 公尺"][self.echo];
        seen(
            format!(
                "{} 個點、訊號比雜訊高 {} dB、{echo}、保護段{}",
                POINTS[self.points],
                SNRS[self.snr],
                if self.guard { "開" } else { "關" }
            ),
            self.parts(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    /// 規格的表：點 dB 回音公尺 保護段 | 每秒百萬位元 一萬個錯幾個 最弱那條dB 卡在哪
    const TABLE: &str = "
4 10 0 開 32 7.8 10.0 讀得出來
4 16 0 開 32 0.0 16.0 讀得出來
4 22 0 開 32 0.0 22.0 讀得出來
4 28 0 開 32 0.0 28.0 讀得出來
4 10 120 開 32 96.4 4.0 雜訊
4 16 120 開 32 1.0 10.0 讀得出來
4 22 120 開 32 0.0 16.0 讀得出來
4 28 120 開 32 0.0 22.0 讀得出來
4 10 360 開 32 179.1 3.0 雜訊
4 16 360 開 32 43.8 5.8 回音
4 22 360 開 32 20.8 6.9 回音
4 28 360 開 32 16.2 7.2 回音
16 10 0 開 64 589.9 10.0 雜訊
16 16 0 開 64 17.9 16.0 雜訊
16 22 0 開 64 0.0 22.0 讀得出來
16 28 0 開 64 0.0 28.0 讀得出來
16 10 120 開 64 671.1 4.0 雜訊
16 16 120 開 64 111.0 10.0 雜訊
16 22 120 開 64 2.3 16.0 讀得出來
16 28 120 開 64 0.0 22.0 讀得出來
16 10 360 開 64 997.1 3.0 雜訊
16 16 360 開 64 540.7 5.8 回音
16 22 360 開 64 398.5 6.9 回音
16 28 360 開 64 361.4 7.2 回音
64 10 0 開 96 1429.6 10.0 雜訊
64 16 0 開 96 491.6 16.0 雜訊
64 22 0 開 96 17.5 22.0 雜訊
64 28 0 開 96 0.0 28.0 讀得出來
64 10 120 開 96 1386.3 4.0 雜訊
64 16 120 開 96 549.2 10.0 雜訊
64 22 120 開 96 94.8 16.0 雜訊
64 28 120 開 96 2.3 22.0 讀得出來
64 10 360 開 96 1665.1 3.0 雜訊
64 16 360 開 96 1286.0 5.8 回音
64 22 360 開 96 1122.8 6.9 回音
64 28 360 開 96 1073.8 7.2 回音
4 10 0 關 40 7.8 10.0 讀得出來
4 16 0 關 40 0.0 16.0 讀得出來
4 22 0 關 40 0.0 22.0 讀得出來
4 28 0 關 40 0.0 28.0 讀得出來
4 10 120 關 40 179.1 3.0 雜訊
4 16 120 關 40 43.8 5.8 回音
4 22 120 關 40 20.8 6.9 回音
4 28 120 關 40 16.2 7.2 回音
4 10 360 關 40 309.4 2.7 回音
4 16 360 關 40 153.7 4.3 回音
4 22 360 關 40 118.9 4.7 回音
4 28 360 關 40 110.5 4.9 回音
16 10 0 關 80 589.9 10.0 雜訊
16 16 0 關 80 17.9 16.0 雜訊
16 22 0 關 80 0.0 22.0 讀得出來
16 28 0 關 80 0.0 28.0 讀得出來
16 10 120 關 80 997.1 3.0 雜訊
16 16 120 關 80 540.7 5.8 回音
16 22 120 關 80 398.5 6.9 回音
16 28 120 關 80 361.4 7.2 回音
16 10 360 關 80 1390.1 2.7 回音
16 16 360 關 80 1085.9 4.3 回音
16 22 360 關 80 990.6 4.7 回音
16 28 360 關 80 965.2 4.9 回音
64 10 0 關 120 1429.6 10.0 雜訊
64 16 0 關 120 491.6 16.0 雜訊
64 22 0 關 120 17.5 22.0 雜訊
64 28 0 關 120 0.0 28.0 讀得出來
64 10 120 關 120 1665.1 3.0 雜訊
64 16 120 關 120 1286.0 5.8 回音
64 22 120 關 120 1122.8 6.9 回音
64 28 120 關 120 1073.8 7.2 回音
64 10 360 關 120 1918.3 2.7 回音
64 16 360 關 120 1744.0 4.3 回音
64 22 360 關 120 1683.8 4.7 回音
64 28 360 關 120 1667.2 4.9 回音
";

    fn from_row(points: u32, snr: u32, metres: u32, guard: &str) -> Ofdm {
        let on = if guard == "開" { "on" } else { "off" };
        Ofdm::new(&json!({
            "points": points, "snr": snr, "echo": metres / 15, "guard": on
        }))
    }

    fn all() -> Vec<Ofdm> {
        TABLE
            .trim()
            .lines()
            .map(|row| {
                let f: Vec<&str> = row.split(' ').collect();
                let n = |i: usize| f[i].parse().unwrap();
                from_row(n(0), n(1), n(2), f[3])
            })
            .collect()
    }

    // mutation：保護段、弄髒的量、讀錯機會任一算錯 → 對不上規格的表
    #[test]
    fn 跟規格的表一樣() {
        let all = all();
        assert_eq!(all.len(), 72);
        for (s, row) in all.iter().zip(TABLE.trim().lines()) {
            let want: Vec<&str> = row.split(' ').skip(4).collect();
            let got = format!(
                "{:.0} {:.1} {:.1} {}",
                s.rate(),
                s.errors(),
                s.weakest(),
                s.stuck()
            );
            assert_eq!(got, want.join(" "), "{row}");
        }
    }

    // mutation：點圖的亂數每次不同、散開跟訊號比無關、讀錯判法錯 → 紅
    #[test]
    fn 點圖跟著算出來的走() {
        let wrong = |s: &Ofdm| s.dots().iter().filter(|d| d.wrong).count();
        for s in all() {
            assert_eq!(wrong(&s), wrong(&s));
            // 192 個點讀錯的比例要跟算出來的錯誤率同一個量級
            let bits = f64::from(POINTS[s.points]).log2();
            let expect = (s.errors() / 1e4 * bits * 192.0).min(192.0);
            let got = wrong(&s) as f64;
            assert!(
                (got - expect).abs() <= 6.0 + expect * 0.35,
                "{s:?}: {got} {expect}"
            );
        }
        let (a, b) = (from_row(16, 16, 0, "開"), from_row(16, 22, 0, "開"));
        for (x, y) in a.dots().iter().zip(b.dots()) {
            let (far, near) = (x.got.0 - x.sent.0, y.got.0 - y.sent.0);
            assert!((far - near * 10f64.powf(0.3)).abs() < 1e-9);
        }
    }

    // mutation：換了不寫差多少、重開掉選擇、收了清單外的值 → 紅
    #[test]
    fn 換了寫差幾_重開接回() {
        let params = json!({"points": 16, "snr": 22, "echo": 8, "guard": "on"});
        let mut m = Math::new("ofdm", &params).unwrap();
        assert_eq!(m.parts()[0].lines[0].value, "讀得出來");
        assert_eq!(m.parts()[0].lines[2].value, "2.3 個");
        m.set("guard", 1.0);
        assert_eq!(m.parts()[0].lines[0].value, "回音沒有保護段擋");
        assert_eq!(m.parts()[0].lines[1].value, "80 百萬位元（多 16 百萬位元）");
        m.set("echo", 2.0);
        m.set("guard", 0.0);
        assert_eq!(
            m.parts()[0].lines[0].value,
            "回音超出保護段，訊號再大也沒用"
        );
        super::super::tests::clean(&m, 1);
        let mut again = Math::new("ofdm", &json!({})).unwrap();
        again.load(&m.save());
        assert_eq!(
            again.seen()[0],
            "16 個點、訊號比雜訊高 22 dB、回音多走 360 公尺、保護段開"
        );
        let odd = Ofdm::new(&json!({"points": 8, "snr": 40, "echo": 3, "guard": 1}));
        assert_eq!(odd, Ofdm::new(&json!({})));
    }

    // mutation：窄螢幕字出界或疊在一起 → 紅
    #[test]
    fn 字在畫面裡_不互相疊() {
        for s in all() {
            for w in [328.0, 639.0, 640.0, 800.0] {
                let out = s.prims(0, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                super::super::tests::apart(&out, w, s.height(0, w));
            }
        }
    }
}
