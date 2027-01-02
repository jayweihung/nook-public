//! 降頻：鏡像和直流（課 chip-rf-arch-01）。中頻放得遠，前面的濾波器擋得住鏡像；放近了濾波器沒用，
//! 要靠兩路相減；放到 0，鏡像就是自己，換成本地振盪漏出去變成的直流蓋過訊號。
use super::inference::{index, press, saved, seen};
use super::*;

/// 中頻（MHz）
const MIDS: [u32; 3] = [100, 2, 0];
const PATHS: [u32; 2] = [1, 2];
/// 兩路的角度誤差（度）
const DEGS: [u32; 3] = [0, 1, 5];
/// 以下都是 dBm：要聽的、很強的別台、雜訊底、本地振盪漏回來的
const WANT: f64 = -80.0;
const LOUD: f64 = -50.0;
const FLOOR: f64 = -100.0;
const LEAK: f64 = -60.0;
/// 要聽的頻率（MHz）
const F0: f64 = 2440.0;
/// 高這麼多 dB 才聽得清楚
const CLEAR: f64 = 10.0;
/// 「混一次」滑到一半的畫格數（畫面隔一下走一格）
const FRAMES: u8 = 2;

const SIDE: f64 = 10.0;
const HEAD: f64 = 44.0;
/// 圖的直軸（dBm）
const LOW: f64 = -120.0;
const HIGH: f64 = -40.0;
/// 圖本身的高
const PLOT: f64 = 140.0;
/// 一張圖連標題、刻度、圖例占的高
const BLOCK: f64 = 22.0 + PLOT + 28.0 + 3.0 * 18.0 + 8.0;
const HEIGHT: f64 = HEAD + 10.0 + 2.0 * BLOCK;

fn mw(dbm: f64) -> f64 {
    10f64.powf(dbm / 10.0)
}

fn db(p: f64) -> f64 {
    10.0 * p.log10()
}

/// 天線後面的濾波器：三級共振腔，每級 Q = 50，離中心 mhz 擋掉幾 dB
fn front(mhz: f64) -> f64 {
    3.0 * db(1.0 + (2.0 * 50.0 * mhz / F0).powi(2))
}

/// 兩路差 90 度加上 deg 的誤差，能把鏡像壓低幾 dB
fn split(deg: u32) -> f64 {
    if deg == 0 {
        f64::INFINITY
    } else {
        -20.0 * (f64::from(deg).to_radians() / 2.0).tan().log10()
    }
}

/// 負號用「−」
fn signed(v: f64) -> String {
    format!("{v:.1}").replace('-', "−")
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Mixdown {
    mid: usize,
    paths: usize,
    deg: usize,
    block: bool,
    /// 「混一次」滑到第幾格；0＝沒在滑
    frame: u8,
    /// 換之前的三個數字
    last: Option<[Option<f64>; 3]>,
}

/// 算出來的：鏡像剩多少（全部壓掉是負無限大）、比雜的高多少、直流（中頻 0 才有）
struct Out {
    img: f64,
    above: f64,
    dc: Option<f64>,
}

impl Mixdown {
    pub(super) fn new(params: &Value) -> Self {
        let pick = |key: &str, list: &[u32], default: usize| {
            let v = params[key].as_u64();
            list.iter()
                .position(|n| v == Some(u64::from(*n)))
                .unwrap_or(default)
        };
        Self {
            mid: pick("mid", &MIDS, 1),
            paths: pick("paths", &PATHS, 0),
            deg: pick("deg", &DEGS, 1),
            block: params["block"].as_bool().unwrap_or(false),
            frame: 0,
            last: None,
        }
    }

    fn mhz(&self) -> f64 {
        f64::from(MIDS[self.mid])
    }

    fn zero(&self) -> bool {
        MIDS[self.mid] == 0
    }

    fn two(&self) -> bool {
        PATHS[self.paths] == 2
    }

    fn go(&self) -> Out {
        // 中頻 0：鏡像就是自己
        let loud = if self.zero() { WANT } else { LOUD };
        let pushed = if self.two() {
            split(DEGS[self.deg])
        } else {
            0.0
        };
        let img = loud - front(2.0 * self.mhz()) - pushed;
        let mut bad = mw(FLOOR) + mw(img);
        let dc = self.zero().then_some(LEAK);
        if self.zero() {
            // 擋直流會順手切掉訊號中間的 1 %
            bad += if self.block {
                mw(WANT) * 0.01
            } else {
                mw(LEAK)
            };
        }
        Out {
            img,
            above: WANT - db(bad),
            dc,
        }
    }

    fn clear(&self) -> bool {
        self.go().above >= CLEAR
    }

    /// 最上面那句
    fn headline(&self) -> String {
        let out = self.go();
        if self.clear() {
            return format!("聽得清楚，比雜的高 {} dB", signed(out.above));
        }
        let why = match out.dc {
            Some(dc) if !self.block && dc > out.img => "直流",
            Some(_) => "自己的鏡像",
            None => "鏡像",
        };
        format!("聽不清楚：{why}")
    }

    /// [前面濾掉, 兩路再壓低, 比雜的高]；不是數字（沒有、全部）的是 None
    fn numbers(&self) -> [Option<f64>; 3] {
        let pushed = (self.two() && DEGS[self.deg] > 0).then(|| split(DEGS[self.deg]));
        [Some(front(2.0 * self.mhz())), pushed, Some(self.go().above)]
    }

    fn lines(&self) -> Vec<Line> {
        let now = self.numbers();
        let tone = if self.clear() { Tone::Good } else { Tone::Bad };
        let mut out = vec![line("結果", self.headline(), tone)];
        for (i, label) in ["前面濾掉", "兩路再壓低", "比雜的高"]
            .into_iter()
            .enumerate()
        {
            let value = match now[i] {
                Some(v) => format!("{} dB", signed(v)),
                None if self.two() => "全部".into(),
                None => "沒有".into(),
            };
            let before = self.last.and_then(|l| l[i]);
            let moved = now[i].zip(before).map_or(String::new(), |(v, was)| {
                let d = v - was;
                if d.abs() < 0.05 {
                    "（沒變）".into()
                } else {
                    let way = if d > 0.0 { "多" } else { "少" };
                    format!("（{way} {:.1} dB）", d.abs())
                }
            });
            out.push(line(label, format!("{value}{moved}"), Tone::Plain));
        }
        out
    }

    /// 上圖的橫軸（MHz）
    fn air(&self) -> (f64, f64) {
        match MIDS[self.mid] {
            100 => (2200.0, 2480.0),
            2 => (2432.0, 2444.0),
            _ => (2436.0, 2444.0),
        }
    }

    /// 下圖的橫軸（MHz）
    fn base(&self) -> (f64, f64) {
        if self.zero() {
            (-4.0, 4.0)
        } else {
            (0.0, 2.0 * self.mhz())
        }
    }

    /// 橫軸上的 v 在哪；右邊留地方給最後一個刻度的字
    fn x(w: f64, (lo, hi): (f64, f64), v: f64) -> f64 {
        let (left, right) = (SIDE + 36.0, w - SIDE - 16.0);
        left + (right - left) * (v - lo) / (hi - lo)
    }

    /// 圖頂在 top 時，dbm 在哪
    fn y(top: f64, dbm: f64) -> f64 {
        top + PLOT * (HIGH - dbm.clamp(LOW, HIGH)) / (HIGH - LOW)
    }

    /// 從圖底長到 dbm 的一根；比圖底還低就不畫
    fn stem(out: &mut Vec<Prim>, x: f64, top: f64, dbm: f64, wide: f64, color: u32) {
        let (head, foot) = (Self::y(top, dbm), top + PLOT);
        if foot - head > 0.0 {
            fill(out, x - wide / 2.0, head, wide, foot - head, color);
        }
    }

    /// 標題、直軸、橫軸上的刻度
    fn axes(
        out: &mut Vec<Prim>,
        w: f64,
        top: f64,
        title: &str,
        range: (f64, f64),
        ticks: &[f64],
        c: &WaveColors,
    ) {
        text(out, title, SIDE, top - 14.0, c.c.fg, TextAlign::Left);
        let (left, right) = (Self::x(w, range, range.0), Self::x(w, range, range.1));
        let faint = mix(c.c.bg, c.c.line, 0.7);
        for dbm in [-40.0, -60.0, -80.0, -100.0, -120.0] {
            let y = Self::y(top, dbm);
            segment(out, (left, y), (right, y), faint, 1.0, false);
            let name = num(dbm, 0).replace('-', "−");
            text(out, name, left - 4.0, y, c.c.muted, TextAlign::Right);
        }
        for (i, &v) in ticks.iter().enumerate() {
            if ticks[..i].contains(&v) {
                continue;
            }
            let name = num(v, 0).replace('-', "−");
            let (x, y) = (Self::x(w, range, v), top + PLOT + 16.0);
            text(out, name, x, y, c.c.muted, TextAlign::Center);
        }
    }

    /// 圖下面的圖例：一列兩個
    fn legend(out: &mut Vec<Prim>, w: f64, top: f64, items: &[(String, u32)]) {
        for (i, (said, color)) in items.iter().enumerate() {
            let x = SIDE + (i % 2) as f64 * (w / 2.0 - SIDE);
            let y = top + PLOT + 36.0 + (i / 2) as f64 * 18.0;
            text(out, said.as_str(), x, y, *color, TextAlign::Left);
        }
    }

    /// 天線收到的
    fn antenna(&self, w: f64, top: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let range = self.air();
        let x = |v| Self::x(w, range, v);
        let mid = self.mhz();
        let (image, local) = (F0 - 2.0 * mid, F0 - mid);
        let ticks = [image, local, F0];
        Self::axes(out, w, top, "天線收到的（MHz、dBm）", range, &ticks, c);
        segment(
            out,
            (x(local), top),
            (x(local), top + PLOT),
            c.c.fg,
            1.5,
            true,
        );
        if MIDS[self.mid] == 100 {
            // 濾波器：貼著圖頂是不擋，往下掉幾 dB 就是擋幾 dB
            let path = (0..=140)
                .map(|i| {
                    let f = range.0 + (range.1 - range.0) * f64::from(i) / 140.0;
                    let (px, py) = (x(f), Self::y(top, HIGH - front((f - F0).abs())));
                    if i == 0 {
                        PathOp::MoveTo(px, py)
                    } else {
                        PathOp::LineTo(px, py)
                    }
                })
                .collect();
            out.push(Prim::Stroke {
                path,
                color: css(c.z),
                width: 2.0,
                dash: Vec::new(),
                cap: LineCap::Round,
            });
        }
        if !self.zero() {
            Self::stem(out, x(image), top, LOUD, 6.0, c.c.muted);
        }
        Self::stem(out, x(F0), top, WANT, 6.0, c.c.accent);
        // 鏡像的位置：空框
        let head = Self::y(top, LOUD) - 4.0;
        frame_w(
            out,
            x(image) - 7.0,
            head,
            14.0,
            top + PLOT - head,
            c.c.fg,
            1.5,
        );
        let mut items = vec![("要聽的 −80".to_string(), c.c.accent)];
        if !self.zero() {
            items.push(("很強的別台 −50".into(), c.c.muted));
        }
        items.push(("虛線：本地振盪".into(), c.c.fg));
        items.push(("空框：鏡像位置".into(), c.c.fg));
        if MIDS[self.mid] == 100 {
            items.push(("曲線：濾波器".into(), c.z));
        }
        Self::legend(out, w, top, &items);
    }

    /// 降下來以後
    fn after(&self, w: f64, top: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let range = self.base();
        let x = |v| Self::x(w, range, v);
        let mid = self.mhz();
        let ticks = [range.0, mid, range.1];
        Self::axes(out, w, top, "降下來以後（MHz、dBm）", range, &ticks, c);
        let floor = Self::y(top, FLOOR);
        segment(
            out,
            (x(range.0), floor),
            (x(range.1), floor),
            c.c.fg,
            1.5,
            true,
        );
        if self.frame > 0 {
            return;
        }
        let r = self.go();
        // 訊號寬、鏡像窄疊在上面：誰高誰低都看得到
        let (wide, narrow) = if self.zero() {
            (28.0, 16.0)
        } else {
            (14.0, 6.0)
        };
        let at = x(mid);
        Self::stem(out, at, top, WANT, wide, c.c.accent);
        Self::stem(out, at, top, r.img, narrow, c.x);
        let image = if r.img == f64::NEG_INFINITY {
            "鏡像：沒有了".to_string()
        } else {
            format!("鏡像 {}", signed(r.img))
        };
        let mut items = vec![
            ("要聽的 −80".to_string(), c.c.accent),
            (image, c.x),
            ("虛線：雜訊 −100".into(), c.c.fg),
        ];
        if let Some(dc) = r.dc {
            if self.block {
                let head = Self::y(top, dc);
                // 訊號中間挖掉一條細縫，直流剩空框
                let slit = Self::y(top, WANT);
                fill(out, at - 2.0, slit, 4.0, top + PLOT - slit, c.c.bg);
                frame(out, at - 4.0, head, 8.0, top + PLOT - head, c.c.fg);
                items.push(("直流：擋掉了".into(), c.c.fg));
            } else {
                Self::stem(out, at, top, dc, 4.0, c.c.fg);
                items.push(("直流 −60".into(), c.c.fg));
            }
        }
        Self::legend(out, w, top, &items);
    }

    /// 「混一次」滑到一半：要聽的和鏡像位置那根，從上圖往下圖同一個位置走
    fn flying(&self, w: f64, (up, down): (f64, f64), c: &WaveColors, out: &mut Vec<Prim>) {
        let t = f64::from(self.frame) / f64::from(FRAMES + 1);
        let between = |a: f64, b: f64| a + (b - a) * t;
        let to = Self::x(w, self.base(), self.mhz());
        let img = self.go().img;
        let mut moving = vec![(F0, WANT, WANT, c.c.accent, 6.0)];
        if !self.zero() {
            moving.push((F0 - 2.0 * self.mhz(), LOUD, img, c.x, 4.0));
        }
        for (f, from_dbm, to_dbm, color, wide) in moving {
            let x = between(Self::x(w, self.air(), f), to);
            let head = between(Self::y(up, from_dbm), Self::y(down, to_dbm));
            let foot = between(up + PLOT, down + PLOT);
            fill(out, x - wide / 2.0, head, wide, foot - head, color);
        }
    }
}

impl Panel for Mixdown {
    fn parts(&self) -> Vec<Part> {
        let pick = |key: &str, label: &str, options: &[&str], at| Knob::Pick {
            key: key.into(),
            label: label.into(),
            options: options.iter().map(|s| s.to_string()).collect(),
            at,
        };
        vec![Part {
            knobs: vec![
                pick("mid", "中頻", &["100 MHz", "2 MHz", "0"], self.mid),
                pick("paths", "幾路", &["一路", "兩路"], self.paths),
                pick(
                    "deg",
                    "角度誤差（兩路才有用）",
                    &["0 度", "1 度", "5 度"],
                    self.deg,
                ),
                pick(
                    "block",
                    "擋直流（中頻 0 才有用）",
                    &["關", "開"],
                    usize::from(self.block),
                ),
                press("mix", "混一次"),
            ],
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, _: f64) -> f64 {
        HEIGHT
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let tone = if self.clear() { c.c.accent } else { c.x };
        fill(
            &mut out,
            SIDE,
            4.0,
            w - 2.0 * SIDE,
            HEAD - 4.0,
            mix(c.c.bg, tone, 0.18),
        );
        let y = 4.0 + (HEAD - 4.0) / 2.0;
        text(
            &mut out,
            self.headline(),
            w / 2.0,
            y,
            c.c.fg,
            TextAlign::Center,
        );
        let up = HEAD + 10.0 + 22.0;
        let down = up + BLOCK;
        self.antenna(w, up, c, &mut out);
        self.after(w, down, c, &mut out);
        if self.frame > 0 {
            self.flying(w, (up, down), c, &mut out);
        }
        out
    }

    fn playing(&self) -> bool {
        self.frame > 0
    }

    fn set(&mut self, key: &str, v: f64) {
        let before = self.numbers();
        let was = (self.mid, self.paths, self.deg, self.block);
        match key {
            "mid" => self.mid = index(v, MIDS.len() - 1),
            "paths" => self.paths = index(v, PATHS.len() - 1),
            // 用不到的時候按了不動
            "deg" if self.two() => self.deg = index(v, DEGS.len() - 1),
            "block" if self.zero() => self.block = index(v, 1) == 1,
            "mix" => self.frame = 1,
            "pause" => self.frame = 0,
            "tick" if self.frame > 0 => self.frame = (self.frame + 1) % (FRAMES + 1),
            _ => {}
        }
        if was != (self.mid, self.paths, self.deg, self.block) {
            self.last = Some(before);
            self.frame = 0;
        }
    }

    fn save(&self) -> Value {
        json!({"mid": self.mid, "paths": self.paths, "deg": self.deg, "block": self.block})
    }

    fn load(&mut self, v: &Value) {
        self.mid = saved(v, "mid", self.mid, MIDS.len() - 1);
        self.paths = saved(v, "paths", self.paths, PATHS.len() - 1);
        self.deg = saved(v, "deg", self.deg, DEGS.len() - 1);
        self.block = v["block"].as_bool().unwrap_or(self.block);
        (self.frame, self.last) = (0, None);
    }

    fn seen(&self) -> Vec<String> {
        seen(
            format!(
                "中頻 {}、{}、角度誤差 {} 度、擋直流{}",
                ["100 MHz", "2 MHz", "0"][self.mid],
                ["一路", "兩路"][self.paths],
                DEGS[self.deg],
                if self.block { "開" } else { "關" }
            ),
            self.parts(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    /// 規格的表：中頻 幾路 誤差 擋直流 | 鏡像dBm 比雜的高dB
    const TABLE: &str = "
100 1 0 關 -105.0 18.8
100 1 0 開 -105.0 18.8
100 1 1 關 -105.0 18.8
100 1 1 開 -105.0 18.8
100 1 5 關 -105.0 18.8
100 1 5 開 -105.0 18.8
100 2 0 關 沒有 20.0
100 2 0 開 沒有 20.0
100 2 1 關 -146.2 20.0
100 2 1 開 -146.2 20.0
100 2 5 關 -132.2 20.0
100 2 5 開 -132.2 20.0
2 1 0 關 -50.3 -29.7
2 1 0 開 -50.3 -29.7
2 1 1 關 -50.3 -29.7
2 1 1 開 -50.3 -29.7
2 1 5 關 -50.3 -29.7
2 1 5 開 -50.3 -29.7
2 2 0 關 沒有 20.0
2 2 0 開 沒有 20.0
2 2 1 關 -91.5 11.0
2 2 1 開 -91.5 11.0
2 2 5 關 -77.5 -2.5
2 2 5 開 -77.5 -2.5
0 1 0 關 -80.0 -20.0
0 1 0 開 -80.0 -0.1
0 1 1 關 -80.0 -20.0
0 1 1 開 -80.0 -0.1
0 1 5 關 -80.0 -20.0
0 1 5 開 -80.0 -0.1
0 2 0 關 沒有 -20.0
0 2 0 開 沒有 17.0
0 2 1 關 -121.2 -20.0
0 2 1 開 -121.2 17.0
0 2 5 關 -107.2 -20.0
0 2 5 開 -107.2 16.6
";

    fn from_row(mid: u32, paths: u32, deg: u32, block: &str) -> Mixdown {
        Mixdown::new(&json!({"mid": mid, "paths": paths, "deg": deg, "block": block == "開"}))
    }

    fn all() -> Vec<Mixdown> {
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

    // mutation：濾波器、兩路壓低、直流、切掉的 1 % 任一算錯 → 對不上規格的表
    #[test]
    fn 跟規格的表一樣() {
        let all = all();
        assert_eq!(all.len(), 36);
        for (s, row) in all.iter().zip(TABLE.trim().lines()) {
            let want: Vec<&str> = row.split(' ').skip(4).collect();
            let r = s.go();
            let img = if r.img == f64::NEG_INFINITY {
                "沒有".to_string()
            } else {
                format!("{:.1}", r.img)
            };
            assert_eq!(format!("{img} {:.1}", r.above), want.join(" "), "{row}");
        }
    }

    // mutation：10 dB 的界線、最大的原因判錯 → 紅
    #[test]
    fn 最上面那句() {
        let said = |mid, paths, deg, block| from_row(mid, paths, deg, block).headline();
        assert_eq!(said(2, 2, 1, "關"), "聽得清楚，比雜的高 11.0 dB");
        assert_eq!(said(2, 1, 1, "關"), "聽不清楚：鏡像");
        assert_eq!(said(2, 2, 5, "關"), "聽不清楚：鏡像");
        assert_eq!(said(0, 1, 1, "關"), "聽不清楚：直流");
        assert_eq!(said(0, 2, 0, "關"), "聽不清楚：直流");
        assert_eq!(said(0, 1, 1, "開"), "聽不清楚：自己的鏡像");
        assert_eq!(said(0, 2, 5, "開"), "聽得清楚，比雜的高 16.6 dB");
    }

    fn values(m: &Math) -> Vec<String> {
        m.parts()[0].lines.iter().map(|l| l.value.clone()).collect()
    }

    // mutation：沒寫差多少、用不到的旋鈕按了會動、重開掉選擇、收了清單外的值 → 紅
    #[test]
    fn 換了寫差幾_用不到的不動_重開接回() {
        let mut m = Math::new("mixdown", &json!({})).unwrap();
        assert_eq!(values(&m), ["聽不清楚：鏡像", "0.3 dB", "沒有", "−29.7 dB"]);
        m.set("deg", 2.0);
        m.set("block", 1.0);
        assert_eq!(m, Math::new("mixdown", &json!({})).unwrap());
        m.set("paths", 1.0);
        assert_eq!(values(&m)[2], "41.2 dB");
        assert_eq!(values(&m)[3], "11.0 dB（多 40.6 dB）");
        m.set("deg", 0.0);
        assert_eq!(values(&m)[2], "全部");
        m.set("mid", 2.0);
        m.set("block", 1.0);
        assert_eq!(values(&m)[3], "17.0 dB（多 37.0 dB）");
        super::super::tests::clean(&m, 1);
        let seen = m.seen();
        assert_eq!(seen[0], "中頻 0、兩路、角度誤差 0 度、擋直流開");
        assert_eq!(seen[1], "結果 聽得清楚，比雜的高 17.0 dB");
        assert_eq!(seen.len(), 5);
        let mut again = Math::new("mixdown", &json!({})).unwrap();
        again.load(&m.save());
        assert_eq!(again.save(), m.save());
        assert_eq!(again.seen()[0], seen[0]);
        let odd = json!({"mid": 50, "paths": 3, "deg": 2, "block": "on"});
        assert_eq!(Mixdown::new(&odd), Mixdown::new(&json!({})));
        let plain = json!({"mid": 2, "paths": 1, "deg": 1, "block": false});
        assert_eq!(Mixdown::new(&plain), Mixdown::new(&json!({})));
    }

    // mutation：混一次不會停、滑的時候下圖已經畫好、暫停或換控制沒收掉 → 紅
    #[test]
    fn 混一次走完就停() {
        let mut m = Math::new("mixdown", &json!({})).unwrap();
        let still = m.clone();
        let draw = |m: &Math| m.prims(0, 328.0, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
        m.set("tick", 0.0);
        assert!(!m.playing());
        m.set("mix", 0.0);
        let first = draw(&m);
        assert!(m.playing() && first != draw(&still));
        m.set("tick", 0.0);
        assert!(m.playing() && draw(&m) != first);
        m.set("tick", 0.0);
        assert!(!m.playing());
        assert_eq!(m, still);
        m.set("mix", 0.0);
        m.set("pause", 0.0);
        assert_eq!(m, still);
        m.set("mix", 0.0);
        m.set("mid", 0.0);
        assert!(!m.playing());
    }

    // mutation：窄螢幕字出界或疊在一起、長條畫出框 → 紅
    #[test]
    fn 字在畫面裡_不互相疊() {
        for mut s in all() {
            for frame in 0..=FRAMES {
                s.frame = frame;
                for w in [328.0, 639.0, 720.0, 800.0] {
                    let out = s.prims(0, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                    super::super::tests::apart(&out, w, HEIGHT);
                    for p in &out {
                        if let Prim::Rect { x, y, w: bw, h, .. } = p {
                            assert!(*x >= 0.0 && x + bw <= w + 0.01, "{x} {bw} {w}");
                            assert!(*y >= 0.0 && *h >= 0.0 && y + h <= HEIGHT, "{y} {h}");
                        }
                    }
                }
            }
        }
    }

    /// 看樣子：NOOK_MIXDOWN_SVG=<資料夾> cargo test -p nook-draw 畫降頻樣張 -- --ignored
    #[test]
    #[ignore]
    fn 畫降頻樣張() {
        use qt_chart::render::svg::{svg, Layer};
        let Some(dir) = std::env::var_os("NOOK_MIXDOWN_SVG") else {
            return;
        };
        let theme = crate::chip_theme::WAVE;
        for (name, mid, paths) in [
            ("if100-1path", 100, 1),
            ("if2-2path", 2, 2),
            ("if0-2path", 0, 2),
        ] {
            for w in [720.0, 328.0] {
                let s = from_row(mid, paths, 1, "關");
                let p = s.prims(0, w, &theme, &FixedWidthMeasurer);
                let layer = Layer {
                    origin: (0.0, 0.0),
                    clip: (0.0, 0.0, w, HEIGHT),
                    prims: &p,
                };
                let s = svg(w, HEIGHT, 1.0, &css(theme.c.bg), &[layer]);
                let file = std::path::Path::new(&dir).join(format!("{name}-{w}.svg"));
                std::fs::write(file, s).unwrap();
            }
        }
    }
}
