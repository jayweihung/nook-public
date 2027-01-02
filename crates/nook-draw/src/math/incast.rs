//! 很多台灌一台（#1452，課 chip-net-flow-01）。都不管會掉封包；只喊停不掉，可是同一條線上要去別處的
//! 也被擋；只提醒不擋別人，可是第一下來不及；兩個一起才都顧到，線太長時連喊停都來不及。
//! 照規格的程式一步 50 ns 走 1 ms，加減乘除的順序照抄。
use super::inference::{index, saved, seen};
use super::*;

const SENDERS: [u32; 3] = [2, 4, 8];
const METERS: [u32; 3] = [10, 300, 2000];
const HOWS: [&str; 4] = ["none", "stop", "mark", "both"];

/// 線速 100 Gb/s＝每步幾 byte
const LINE: f64 = 625.0;
const BUF: f64 = 1_000_000.0;
const XOFF: f64 = 200_000.0;
const XON: f64 = 150_000.0;
const MARK: f64 = 100_000.0;
const UP: f64 = 0.02;
const STEPS: usize = 20_000;
/// 每幾步記一點來畫（20 步＝1 微秒）
const EVERY: usize = 20;
const POINTS: usize = STEPS / EVERY;
/// 「只看前面」看幾微秒
const EARLY: usize = 50;

const SIDE: f64 = 10.0;
/// 比這窄，小圖在上、主圖在下
const NARROW: f64 = 640.0;
const HEAD: f64 = 36.0;
const NET: f64 = 130.0;
const NET_WIDE: f64 = 200.0;
const PLOT: f64 = 210.0;
/// 主圖左邊放刻度的寬
const AXIS: f64 = 40.0;

/// 一微秒裡的樣子
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Sample {
    /// 這一微秒最後緩衝裡有多少（byte）
    queue: f64,
    /// 這一微秒有掉、有被喊停
    lost: bool,
    stopped: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Run {
    /// 掉了、出口送出、去別處能走（比例）
    lost: f64,
    out: f64,
    free: f64,
    /// 緩衝最高（byte）
    peak: f64,
    samples: Vec<Sample>,
}

fn go(n: u32, meters: u32, how: usize) -> Run {
    let n = f64::from(n);
    let (stops, marks) = (how == 1 || how == 3, how == 2 || how == 3);
    // 單程幾步、提醒繞一圈幾步
    let d = ((f64::from(meters) * 5.0 / 50.0).round() as usize).max(1);
    let around = 400 + 2 * d;
    let mut wire = vec![0.0_f64; d];
    let mut word = vec![false; d];
    let (mut q, mut lost, mut out, mut came, mut held) = (0.0_f64, 0.0, 0.0, 0.0, 0.0);
    let (mut pause, mut rate, mut goal, mut alpha) = (false, 1.0_f64, 1.0_f64, 1.0);
    let (mut marked, mut peak) = (0u32, 0.0_f64);
    let mut samples = Vec::with_capacity(POINTS);
    let mut now = Sample::default();
    for t in 0..STEPS {
        // 送的人現在聽到的
        let stop = word[t % d];
        word[t % d] = pause;
        let arrive = wire[t % d];
        wire[t % d] = if stop { 0.0 } else { n * LINE * rate };
        held += f64::from(u8::from(stop));
        came += arrive;
        q += arrive;
        if q > BUF {
            lost += q - BUF;
            q = BUF;
            now.lost = true;
        }
        let sent = q.min(LINE);
        q -= sent;
        out += sent;
        peak = peak.max(q);
        if stops {
            if q >= XOFF {
                pause = true;
            } else if q <= XON {
                pause = false;
            }
        }
        if marks {
            marked += u32::from(q > MARK);
            if (t + 1) % around == 0 {
                let f = f64::from(marked) / around as f64;
                marked = 0;
                // 最近被提醒得多不多
                alpha += (f - alpha) / 4.0;
                if f != 0.0 {
                    goal = rate;
                    rate *= 1.0 - alpha / 2.0;
                } else {
                    goal = (goal + UP).min(1.0);
                    rate = (rate + goal) / 2.0;
                }
            }
        }
        now.stopped |= stop;
        if (t + 1) % EVERY == 0 {
            now.queue = q;
            samples.push(now);
            now = Sample::default();
        }
    }
    Run {
        lost: lost / came,
        out: out / (LINE * STEPS as f64),
        free: 1.0 - held / STEPS as f64,
        peak,
        samples,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Incast {
    senders: usize,
    meters: usize,
    how: usize,
    /// 只看前 50 微秒
    early: bool,
    /// 直線走到第幾微秒
    at: usize,
    playing: bool,
    dragging: bool,
    run: Run,
    /// 換之前的四個數字
    last: Option<[f64; 4]>,
}

impl Incast {
    pub(super) fn new(params: &Value) -> Self {
        let pick = |key: &str, list: &[u32], default: usize| {
            let v = params[key].as_u64();
            list.iter()
                .position(|n| v == Some(u64::from(*n)))
                .unwrap_or(default)
        };
        let how = params["how"].as_str();
        let (senders, meters) = (pick("senders", &SENDERS, 2), pick("meters", &METERS, 1));
        let how = HOWS.iter().position(|h| how == Some(h)).unwrap_or(0);
        Self {
            senders,
            meters,
            how,
            early: false,
            at: 0,
            playing: false,
            dragging: false,
            run: go(SENDERS[senders], METERS[meters], how),
            last: None,
        }
    }

    /// 主圖橫軸到第幾微秒
    fn span(&self) -> usize {
        if self.early {
            EARLY
        } else {
            POINTS
        }
    }

    /// [掉了 %, 出口送出 %, 去別處能走 %, 緩衝最高 kB]
    fn numbers(&self) -> [f64; 4] {
        let r = &self.run;
        [
            r.lost * 100.0,
            r.out * 100.0,
            r.free * 100.0,
            r.peak / 1000.0,
        ]
    }

    /// 最上面那句，拆成窄畫面放得下的段落
    fn headline(&self) -> Vec<String> {
        let [lost, _, free, _] = self.numbers();
        if lost >= 0.05 {
            let digits = usize::from(lost < 1.0);
            vec![format!("掉了 {lost:.digits$} %，緩衝放不下")]
        } else if free < 90.0 {
            vec![
                "沒掉，可是去別處的封包".into(),
                format!("只有 {free:.0} % 的時間能走"),
            ]
        } else {
            vec!["沒掉，別人也幾乎不受影響".into()]
        }
    }

    fn lines(&self) -> Vec<Line> {
        let now = self.numbers();
        let good = now[0] < 0.05 && now[2] >= 90.0;
        let said = self.headline().concat();
        let mut out = vec![line(
            "結果",
            said,
            if good { Tone::Good } else { Tone::Bad },
        )];
        for (i, (label, unit, digits)) in [
            ("掉了", "%", 1),
            ("出口送出", "%", 1),
            ("去別處能走的時間", "%", 1),
            ("緩衝最高", "kB", 0),
        ]
        .into_iter()
        .enumerate()
        {
            let moved = self.last.map_or(String::new(), |l| {
                let d = now[i] - l[i];
                if d.abs() < 0.5 / 10f64.powi(digits as i32) {
                    "（沒變）".into()
                } else {
                    let way = if d > 0.0 { "多" } else { "少" };
                    format!("（{way} {:.digits$} {unit}）", d.abs())
                }
            });
            let value = format!("{:.digits$} {unit}{moved}", now[i]);
            out.push(line(label, value, Tone::Plain));
        }
        out
    }

    /// 直線所在那一微秒（還沒開始就是開頭）
    fn here(&self) -> Sample {
        self.at
            .checked_sub(1)
            .map_or_else(Sample::default, |i| self.run.samples[i])
    }

    /// N 台接到同一個出口，旁邊一條細線去另一個閒著的出口
    fn net(&self, left: f64, top: f64, wide: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let here = self.here();
        let n = SENDERS[self.senders] as usize;
        let line = if here.stopped { c.x } else { c.c.accent };
        let (box_x, box_w) = (left + wide * 0.42, 34.0);
        let (top, high) = (top + 18.0, NET - 38.0);
        text(
            out,
            format!("{n} 台"),
            left,
            top - 10.0,
            c.c.muted,
            TextAlign::Left,
        );
        let step = (high - 20.0) / n as f64;
        for i in 0..n {
            let y = top + step * (i as f64 + 0.5);
            fill(out, left, y - 3.0, 14.0, 6.0, c.c.line);
            segment(out, (left + 14.0, y), (box_x, y), line, 1.5, here.stopped);
        }
        // 交換器的緩衝：裝到幾成
        frame(out, box_x, top, box_w, high - 20.0, c.c.fg);
        let full = (here.queue / BUF) * (high - 22.0);
        let color = if here.lost { c.x } else { c.c.accent };
        fill(
            out,
            box_x + 1.0,
            top + high - 21.0 - full,
            box_w - 2.0,
            full,
            color,
        );
        let mid = top + (high - 20.0) / 2.0;
        let end = left + wide - 2.0;
        segment(out, (box_x + box_w, mid), (end, mid), c.c.fg, 3.0, false);
        text(out, "出口", end, mid - 12.0, c.c.fg, TextAlign::Right);
        // 去別處的細線：從第一台那條進來，往閒著的出口
        let low = top + high - 8.0;
        segment(out, (left + 14.0, low), (end, low), line, 1.0, here.stopped);
        let said = if here.stopped {
            "去別處的也停了"
        } else {
            "去別處的照走"
        };
        let color = if here.stopped { c.x } else { c.c.muted };
        text(out, said, end, low + 11.0, color, TextAlign::Right);
    }

    /// (小圖的左、上、寬, 主圖的左、上、寬)
    fn layout(w: f64) -> ([f64; 3], [f64; 3]) {
        let full = w - 2.0 * SIDE;
        if w < NARROW {
            ([SIDE, HEAD + 8.0, full], [SIDE, HEAD + 16.0 + NET, full])
        } else {
            let left = SIDE + NET_WIDE + 20.0;
            (
                [SIDE, HEAD + 30.0, NET_WIDE],
                [left, HEAD + 8.0, w - SIDE - left],
            )
        }
    }

    /// 主圖畫線那一塊的左右
    fn axis(w: f64) -> (f64, f64) {
        let (_, [left, _, wide]) = Self::layout(w);
        (left + AXIS, left + wide - 8.0)
    }

    fn plot(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let (_, [left, top, _]) = Self::layout(w);
        let (x0, x1) = Self::axis(w);
        let (head, foot) = (top + 30.0, top + PLOT);
        let span = self.span();
        let x = |us: usize| x0 + (x1 - x0) * us as f64 / span as f64;
        let y = |q: f64| foot - (foot - head) * q / BUF;
        let title = "緩衝用了多少（kB）";
        text(out, title, left, top + 8.0, c.c.fg, TextAlign::Left);
        segment(out, (x0, foot), (x1, foot), c.c.line, 1.0, false);
        segment(out, (x0, head), (x0, foot), c.c.line, 1.0, false);
        let low = "0";
        text(out, low, x0 - 4.0, foot, c.c.muted, TextAlign::Right);
        let stops = self.how == 1 || self.how == 3;
        let marks = self.how == 2 || self.how == 3;
        for (level, name, used) in [
            (BUF, "滿", true),
            (XOFF, "喊停", stops),
            (MARK, "提醒", marks),
        ] {
            let color = if used {
                c.c.muted
            } else {
                mix(c.c.bg, c.c.muted, 0.35)
            };
            segment(out, (x0, y(level)), (x1, y(level)), color, 1.0, true);
            let label = format!("{name} {}", level / 1000.0);
            let words = if used { c.c.muted } else { color };
            text(out, label, x1, y(level) - 9.0, words, TextAlign::Right);
        }
        // 掉封包的那幾段換警告色
        let mut prev = (x(0), y(0.0));
        for (i, s) in self.run.samples[..span].iter().enumerate() {
            let next = (x(i + 1), y(s.queue));
            let (color, width) = if s.lost {
                (c.x, 4.5)
            } else {
                (c.c.accent, 2.0)
            };
            segment(out, prev, next, color, width, false);
            prev = next;
        }
        // 下面那條細帶：被喊停的時間塗滿
        let band = foot + 8.0;
        frame(out, x0, band, x1 - x0, 10.0, c.c.line);
        let wide = (x1 - x0) / span as f64;
        for (i, s) in self.run.samples[..span].iter().enumerate() {
            if s.stopped {
                fill(out, x(i), band, wide, 10.0, c.x);
            }
        }
        text(out, "停", x0 - 4.0, band + 5.0, c.c.muted, TextAlign::Right);
        let end = if self.early { "50 微秒" } else { "1 ms" };
        text(out, "0", x0, band + 24.0, c.c.muted, TextAlign::Left);
        text(out, end, x1, band + 24.0, c.c.muted, TextAlign::Right);
        if self.at > 0 && self.at <= span {
            let at = x(self.at);
            segment(out, (at, head), (at, band + 10.0), c.c.fg, 1.5, false);
        }
    }

    /// 把直線拉到 x 那裡
    fn seek(&mut self, w: f64, x: f64) {
        let (x0, x1) = Self::axis(w);
        let frac = ((x - x0) / (x1 - x0)).clamp(0.0, 1.0);
        self.at = (frac * self.span() as f64).round() as usize;
        self.playing = false;
    }
}

impl Panel for Incast {
    fn parts(&self) -> Vec<Part> {
        let pick = |key: &str, label: &str, options: &[&str], at| Knob::Pick {
            key: key.into(),
            label: label.into(),
            options: options.iter().map(|s| s.to_string()).collect(),
            at,
        };
        let span = self.span();
        vec![Part {
            knobs: vec![
                pick("senders", "幾台一起送", &["2", "4", "8"], self.senders),
                pick(
                    "meters",
                    "線多長",
                    &["10 公尺", "300 公尺", "2 公里"],
                    self.meters,
                ),
                pick(
                    "how",
                    "怎麼管",
                    &["都不管", "喊停", "提醒", "兩個都用"],
                    self.how,
                ),
                pick(
                    "view",
                    "看哪一段",
                    &["整段 1 ms", "前 50 微秒"],
                    usize::from(self.early),
                ),
                Knob::Slide {
                    key: "at".into(),
                    label: "時間".into(),
                    lo: 0.0,
                    hi: span as f64,
                    step: (span / 100).max(1) as f64,
                    v: self.at.min(span) as f64,
                    text: format!("{} 微秒", self.at.min(span)),
                },
                Knob::Press {
                    key: "play".into(),
                    label: if self.playing { "停" } else { "播放" }.into(),
                },
            ],
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, w: f64) -> f64 {
        let (_, [_, top, _]) = Self::layout(w);
        top + PLOT + 44.0
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let [lost, _, free, _] = self.numbers();
        let tone = if lost < 0.05 && free >= 90.0 {
            c.c.accent
        } else {
            c.x
        };
        fill(
            &mut out,
            SIDE,
            2.0,
            w - 2.0 * SIDE,
            HEAD,
            mix(c.c.bg, tone, 0.18),
        );
        let mut said = self.headline();
        if w >= NARROW {
            said = vec![said.concat()];
        }
        let first = 2.0 + HEAD / 2.0 - 8.0 * (said.len() as f64 - 1.0);
        for (i, part) in said.into_iter().enumerate() {
            let y = first + 16.0 * i as f64;
            text(&mut out, part, w / 2.0, y, c.c.fg, TextAlign::Center);
        }
        let ([left, top, wide], _) = Self::layout(w);
        self.net(left, top, wide, c, &mut out);
        self.plot(w, c, &mut out);
        out
    }

    fn down(&mut self, _: usize, w: f64, x: f64, y: f64) -> bool {
        let (_, [_, top, _]) = Self::layout(w);
        self.dragging = y >= top + 20.0;
        if self.dragging {
            self.seek(w, x);
        }
        self.dragging
    }

    fn drag(&mut self, _: usize, w: f64, x: f64, _: f64) {
        if self.dragging {
            self.seek(w, x);
        }
    }

    fn up(&mut self) {
        self.dragging = false;
    }

    fn playing(&self) -> bool {
        self.playing
    }

    fn set(&mut self, key: &str, v: f64) {
        let before = self.numbers();
        let was = (self.senders, self.meters, self.how);
        match key {
            "senders" => self.senders = index(v, SENDERS.len() - 1),
            "meters" => self.meters = index(v, METERS.len() - 1),
            "how" => self.how = index(v, HOWS.len() - 1),
            "view" => {
                self.early = index(v, 1) == 1;
                (self.at, self.playing) = (0, false);
            }
            "at" => {
                self.at = index(v, self.span());
                self.playing = false;
            }
            "play" => {
                self.playing = !self.playing;
                if self.playing && self.at >= self.span() {
                    self.at = 0;
                }
            }
            "pause" => self.playing = false,
            "tick" if self.playing => {
                self.at = (self.at + (self.span() / 100).max(1)).min(self.span());
                self.playing = self.at < self.span();
            }
            _ => {}
        }
        if was != (self.senders, self.meters, self.how) {
            self.run = go(SENDERS[self.senders], METERS[self.meters], self.how);
            self.last = Some(before);
            (self.at, self.playing) = (0, false);
        }
    }

    fn save(&self) -> Value {
        json!({
            "senders": self.senders, "meters": self.meters, "how": self.how,
            "early": self.early, "at": self.at
        })
    }

    fn load(&mut self, v: &Value) {
        self.senders = saved(v, "senders", self.senders, SENDERS.len() - 1);
        self.meters = saved(v, "meters", self.meters, METERS.len() - 1);
        self.how = saved(v, "how", self.how, HOWS.len() - 1);
        self.early = v["early"].as_bool().unwrap_or(self.early);
        self.at = saved(v, "at", self.at, self.span());
        (self.playing, self.dragging, self.last) = (false, false, None);
        self.run = go(SENDERS[self.senders], METERS[self.meters], self.how);
    }

    fn seen(&self) -> Vec<String> {
        seen(
            format!(
                "{} 台一起送、線長 {}、{}",
                SENDERS[self.senders],
                ["10 公尺", "300 公尺", "2 公里"][self.meters],
                ["都不管", "喊停", "提醒", "兩個都用"][self.how]
            ),
            self.parts(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    /// 規格的表：管法 幾台 公尺 | 掉了% 出口送出% 去別處能走% 最高kB
    const TABLE: &str = "
none 2 10 46.0 100.0 100.0 999
none 2 300 46.0 99.9 100.0 999
none 2 2000 46.0 99.0 100.0 999
none 4 10 73.0 100.0 100.0 999
none 4 300 73.0 99.9 100.0 999
none 4 2000 73.0 99.0 100.0 999
none 8 10 86.5 100.0 100.0 999
none 8 300 86.5 99.9 100.0 999
none 8 2000 86.5 99.0 100.0 999
stop 2 10 0.0 100.0 50.8 201
stop 2 300 0.0 99.9 50.9 238
stop 2 2000 0.0 89.4 46.8 450
stop 4 10 0.0 100.0 25.3 205
stop 4 300 0.0 99.9 25.4 313
stop 4 2000 0.0 91.8 24.4 951
stop 8 10 0.0 100.0 12.7 210
stop 8 300 0.0 99.9 12.9 464
stop 8 2000 42.7 92.0 20.8 999
mark 2 10 0.0 80.3 100.0 276
mark 2 300 0.0 80.7 100.0 317
mark 2 2000 0.0 56.4 100.0 556
mark 4 10 0.4 79.0 100.0 999
mark 4 300 2.0 76.9 100.0 999
mark 4 2000 11.5 69.0 100.0 999
mark 8 10 14.9 82.2 100.0 999
mark 8 300 17.9 81.3 100.0 999
mark 8 2000 34.9 72.2 100.0 999
both 2 10 0.0 85.9 99.6 201
both 2 300 0.0 87.5 99.0 238
both 2 2000 0.0 88.0 95.6 450
both 4 10 0.0 89.9 97.8 205
both 4 300 0.0 89.7 95.9 313
both 4 2000 0.0 89.2 86.8 951
both 8 10 0.0 91.7 95.8 210
both 8 300 0.0 86.0 93.8 464
both 8 2000 8.0 87.8 79.7 999
";

    fn all() -> Vec<Incast> {
        TABLE
            .trim()
            .lines()
            .map(|row| {
                let f: Vec<&str> = row.split(' ').collect();
                let n = |i: usize| f[i].parse::<u32>().unwrap();
                Incast::new(&json!({"how": f[0], "senders": n(1), "meters": n(2)}))
            })
            .collect()
    }

    // mutation：一步裡的順序、喊停或提醒的算法錯 → 對不上規格的表
    #[test]
    fn 跟規格的表一樣() {
        let all = all();
        assert_eq!(all.len(), 36);
        for (s, row) in all.iter().zip(TABLE.trim().lines()) {
            let want: Vec<&str> = row.split(' ').skip(3).collect();
            let [lost, out, free, peak] = s.numbers();
            let got = format!("{lost:.1} {out:.1} {free:.1} {peak:.0}");
            assert_eq!(got, want.join(" "), "{row}");
        }
    }

    // mutation：畫圖的點少了開頭、掉的段落沒記 → 紅
    #[test]
    fn 每微秒一點() {
        for s in all() {
            assert_eq!(s.run.samples.len(), POINTS);
            let lossy = s.run.samples.iter().any(|p| p.lost);
            assert_eq!(lossy, s.run.lost > 0.0, "{s:?}");
            assert_eq!(s.run.samples.iter().any(|p| p.stopped), s.run.free < 1.0);
        }
    }

    // mutation：播不會停、換控制沒歸零、重開掉選擇、收了清單外的值 → 紅
    #[test]
    fn 播放_換了寫差幾_重開接回() {
        let mut m = Math::new("incast", &json!({})).unwrap();
        assert!(!m.playing());
        assert_eq!(m.parts()[0].lines[0].value, "掉了 86 %，緩衝放不下");
        m.set("play", 0.0);
        for _ in 0..100 {
            assert!(m.playing());
            m.set("tick", 0.0);
        }
        assert!(!m.playing());
        m.set("how", 1.0);
        assert_eq!(m.save()["at"], 0);
        assert_eq!(
            m.parts()[0].lines[0].value,
            "沒掉，可是去別處的封包只有 13 % 的時間能走"
        );
        assert_eq!(m.parts()[0].lines[1].value, "0.0 %（少 86.5 %）");
        m.set("view", 1.0);
        m.set("at", 20.0);
        super::super::tests::clean(&m, 1);
        let mut again = Math::new("incast", &json!({})).unwrap();
        again.load(&m.save());
        assert_eq!(again.save(), m.save());
        assert_eq!(again.seen()[0], "8 台一起送、線長 300 公尺、喊停");
        let odd = Incast::new(&json!({"senders": 3, "meters": 5, "how": "x"}));
        assert_eq!(odd, Incast::new(&json!({})));
    }

    // mutation：窄螢幕字出界或疊在一起 → 紅
    #[test]
    fn 字在畫面裡_不互相疊() {
        for mut s in all() {
            for (early, at) in [(false, 0), (false, POINTS), (true, 20)] {
                (s.early, s.at) = (early, at);
                for w in [328.0, 639.0, 640.0, 800.0] {
                    let out = s.prims(0, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                    super::super::tests::apart(&out, w, s.height(0, w));
                }
            }
        }
    }
}
