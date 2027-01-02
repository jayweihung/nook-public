//! 先放大，還是先混頻（#1452，課 chip-rf-noise-01）：接收機四級，放大器跟混頻器對調、放大器增益換三檔，
//! 看整條的雜訊指數、IIP3、最小聽得到的訊號和乾淨的範圍怎麼互相拉扯。
use super::inference::{index, saved, seen};
use super::*;

const GAINS: [f64; 3] = [5.0, 15.0, 25.0];
/// 頻寬（Hz）和聽得懂要多少 SNR（dB）
const BAND: f64 = 20e6;
const SNR: f64 = 10.0;

const SIDE: f64 = 10.0;
/// 比這窄，四個方塊直著排
const NARROW: f64 = 640.0;
const BOX_H: f64 = 46.0;
const GAP: f64 = 14.0;
const PLOT: f64 = 246.0;
/// 直軸 dBm：六種組合都放得下
const LOW: f64 = -110.0;
const HIGH: f64 = -30.0;

/// (名字, 短名, 增益 dB, 雜訊指數 dB, IIP3 dBm)
type Stage = (&'static str, &'static str, f64, f64, f64);

fn stages(lna_first: bool, gain: f64) -> [Stage; 4] {
    let filter = ("濾波器", "濾波", -2.0, 2.0, 99.0);
    let lna = ("LNA", "LNA", gain, 1.5, -5.0);
    let mixer = ("混頻器", "混頻", -6.0, 7.0, 15.0);
    let amp = ("中頻放大", "中頻", 20.0, 6.0, 20.0);
    if lna_first {
        [filter, lna, mixer, amp]
    } else {
        [filter, mixer, lna, amp]
    }
}

fn times(db: f64) -> f64 {
    10f64.powf(db / 10.0)
}

fn db(times: f64) -> f64 {
    10.0 * times.log10()
}

/// 走完前 `n` 級的 (雜訊指數 dB, 增益 dB)
fn upto(chain: &[Stage; 4], n: usize) -> (f64, f64) {
    let (mut noise, mut gain) = (1.0, 1.0);
    for s in &chain[..n] {
        noise += (times(s.3) - 1.0) / gain;
        gain *= times(s.2);
    }
    (db(noise), db(gain))
}

fn iip3(chain: &[Stage; 4]) -> f64 {
    let (mut sum, mut gain) = (0.0, 1.0);
    for s in chain {
        sum += gain / times(s.4);
        gain *= times(s.2);
    }
    -db(sum)
}

fn floor() -> f64 {
    -174.0 + db(BAND)
}

/// [整條雜訊指數, 整條 IIP3, 最小聽得到, 乾淨的範圍]
fn totals(lna_first: bool, gain: f64) -> [f64; 4] {
    let chain = stages(lna_first, gain);
    let (nf, _) = upto(&chain, 4);
    let third = iip3(&chain);
    let noise = floor() + nf;
    [nf, third, noise + SNR, 2.0 / 3.0 * (third - noise)]
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Chain {
    lna_first: bool,
    gain: usize,
    /// 換之前的四個數字
    last: Option<[f64; 4]>,
}

impl Chain {
    pub(super) fn new(params: &Value) -> Self {
        let gain = params["gain"].as_f64().unwrap_or(15.0);
        Self {
            lna_first: params["order"].as_str() != Some("mixer"),
            gain: GAINS.iter().position(|g| *g == gain).unwrap_or(1),
            last: None,
        }
    }

    fn now(&self) -> [f64; 4] {
        totals(self.lna_first, GAINS[self.gain])
    }

    fn lines(&self) -> Vec<Line> {
        let now = self.now();
        [
            ("整條雜訊指數", "dB"),
            ("整條 IIP3", "dBm"),
            ("最小聽得到", "dBm"),
            ("乾淨的範圍", "dB"),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (label, unit))| {
            let moved = self.last.map_or(String::new(), |l| {
                let d = now[i] - l[i];
                if d.abs() < 0.05 {
                    "（沒變）".into()
                } else {
                    let way = if d > 0.0 { "多" } else { "少" };
                    format!("（{way} {:.1} dB）", d.abs())
                }
            });
            let digits = if i == 0 { 2 } else { 1 };
            line(
                label,
                format!("{:.digits$} {unit}{moved}", now[i]),
                Tone::Plain,
            )
        })
        .collect()
    }

    fn boxes_height(w: f64) -> f64 {
        if w < NARROW {
            4.0 * (BOX_H + GAP) - GAP
        } else {
            BOX_H
        }
    }

    fn boxes(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let chain = stages(self.lna_first, GAINS[self.gain]);
        let tall = w < NARROW;
        let wide = if tall {
            w - 2.0 * SIDE
        } else {
            (w - 2.0 * SIDE - 3.0 * GAP) / 4.0
        };
        for (i, s) in chain.iter().enumerate() {
            let (x, y) = if tall {
                (SIDE, SIDE + i as f64 * (BOX_H + GAP))
            } else {
                (SIDE + i as f64 * (wide + GAP), SIDE)
            };
            let tone = if s.1 == "LNA" { c.c.accent } else { c.c.line };
            fill(out, x, y, wide, BOX_H, mix(c.c.bg, tone, 0.18));
            frame(out, x, y, wide, BOX_H, tone);
            let cx = x + wide / 2.0;
            let gain = format!("{}　增益 {} dB", s.0, num(s.2, 0).replace('-', "−"));
            text(out, gain, cx, y + 14.0, c.c.fg, TextAlign::Center);
            let noise = format!("累積雜訊 {:.2} dB", upto(&chain, i + 1).0);
            text(out, noise, cx, y + 32.0, c.c.muted, TextAlign::Center);
            if i < 3 {
                let (a, b) = if tall {
                    ((cx, y + BOX_H + 1.0), (cx, y + BOX_H + GAP - 1.0))
                } else {
                    (
                        (x + wide + 1.0, y + BOX_H / 2.0),
                        (x + wide + GAP - 1.0, y + BOX_H / 2.0),
                    )
                };
                arrow(out, a, b, c.c.muted, 1.5, false);
            }
        }
    }

    /// 走到第幾級時，雜訊底和最小聽得到的訊號（dBm）
    fn levels(&self) -> [(f64, f64); 5] {
        let chain = stages(self.lna_first, GAINS[self.gain]);
        let hear = self.now()[2];
        std::array::from_fn(|i| {
            let (nf, gain) = upto(&chain, i);
            (floor() + nf + gain, hear + gain)
        })
    }

    fn plot(&self, w: f64, top: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let chain = stages(self.lna_first, GAINS[self.gain]);
        text(
            out,
            "實線：最小聽得到的訊號",
            SIDE,
            top,
            c.c.accent,
            TextAlign::Left,
        );
        text(
            out,
            "虛線：雜訊底（dBm）",
            SIDE,
            top + 18.0,
            c.c.muted,
            TextAlign::Left,
        );
        let (left, right) = (SIDE + 38.0, w - SIDE - 18.0);
        let (head, foot) = (top + 34.0, top + PLOT - 40.0);
        let x = |i: usize| left + 18.0 + (right - left - 18.0) * i as f64 / 4.0;
        let y = |v: f64| foot - (foot - head) * (v - LOW) / (HIGH - LOW);
        for tick in [-100.0, -80.0, -60.0, -40.0] {
            let faint = mix(c.c.bg, c.c.line, 0.7);
            segment(out, (left, y(tick)), (right, y(tick)), faint, 1.0, false);
            let name = num(tick, 0).replace('-', "−");
            text(out, name, left - 4.0, y(tick), c.c.muted, TextAlign::Right);
        }
        let levels = self.levels();
        for i in 0..4 {
            let (a, b) = (levels[i], levels[i + 1]);
            segment(
                out,
                (x(i), y(a.1)),
                (x(i + 1), y(b.1)),
                c.c.accent,
                2.0,
                false,
            );
            segment(
                out,
                (x(i), y(a.0)),
                (x(i + 1), y(b.0)),
                c.c.muted,
                1.5,
                true,
            );
        }
        let names = std::iter::once("進來").chain(chain.iter().map(|s| s.1));
        for (i, name) in names.enumerate() {
            let (noise, signal) = levels[i];
            dot_at(out, x(i), y(signal), 3.5, c.c.accent);
            dot_at(out, x(i), y(noise), 3.0, c.c.muted);
            // 兩條線差幾 dB
            let apart = format!("{:.1}", signal - noise);
            text(
                out,
                apart,
                x(i),
                y(signal) - 12.0,
                c.c.fg,
                TextAlign::Center,
            );
            text(out, name, x(i), foot + 14.0, c.c.fg, TextAlign::Center);
        }
        text(
            out,
            "點上的數字：兩條線差幾 dB",
            SIDE,
            foot + 32.0,
            c.c.muted,
            TextAlign::Left,
        );
    }
}

impl Panel for Chain {
    fn parts(&self) -> Vec<Part> {
        vec![Part {
            knobs: vec![
                Knob::Pick {
                    key: "order".into(),
                    label: "順序".into(),
                    options: vec!["放大器在前".into(), "混頻器在前".into()],
                    at: usize::from(!self.lna_first),
                },
                Knob::Pick {
                    key: "gain".into(),
                    label: "LNA 增益（dB）".into(),
                    options: GAINS.iter().map(|g| num(*g, 0)).collect(),
                    at: self.gain,
                },
            ],
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, w: f64) -> f64 {
        SIDE + Self::boxes_height(w) + 22.0 + PLOT
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        self.boxes(w, c, &mut out);
        self.plot(w, SIDE + Self::boxes_height(w) + 22.0, c, &mut out);
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        let before = self.now();
        let was = (self.lna_first, self.gain);
        match key {
            "order" => self.lna_first = index(v, 1) == 0,
            "gain" => self.gain = index(v, GAINS.len() - 1),
            _ => {}
        }
        if was != (self.lna_first, self.gain) {
            self.last = Some(before);
        }
    }

    fn save(&self) -> Value {
        json!({"mixer": !self.lna_first, "gain": self.gain})
    }

    fn load(&mut self, v: &Value) {
        self.lna_first = !v["mixer"].as_bool().unwrap_or(!self.lna_first);
        self.gain = saved(v, "gain", self.gain, GAINS.len() - 1);
        self.last = None;
    }

    fn seen(&self) -> Vec<String> {
        let first = if self.lna_first {
            "放大器在前"
        } else {
            "混頻器在前"
        };
        seen(
            format!("{first}、LNA 增益 {} dB", GAINS[self.gain]),
            self.parts(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    // mutation：級的順序、串接的算式寫錯 → 對不上規格的表
    #[test]
    fn 跟規格的表一樣() {
        for (first, gain, want) in [
            (true, 5.0, "10.08 -3.1 -80.9 58.5"),
            (true, 15.0, "4.82 -4.3 -86.2 61.3"),
            (true, 25.0, "3.65 -9.4 -87.3 58.6"),
            (false, 5.0, "12.17 2.8 -78.8 61.1"),
            (false, 15.0, "10.47 2.4 -80.5 62.0"),
            (false, 25.0, "10.26 -0.1 -80.7 60.4"),
        ] {
            let [nf, third, hear, clean] = totals(first, gain);
            let got = format!("{nf:.2} {third:.1} {hear:.1} {clean:.1}");
            assert_eq!(got, want, "{first} {gain}");
        }
    }

    // mutation：圖上兩條線畫錯 → 最後不是剩 10 dB，或中途變大
    #[test]
    fn 兩條線越走越近_最後剩十() {
        for first in [true, false] {
            for gain in GAINS {
                let mut c = Chain::new(&json!({ "gain": gain }));
                c.lna_first = first;
                let apart: Vec<f64> = c.levels().iter().map(|l| l.1 - l.0).collect();
                assert!(apart.windows(2).all(|p| p[1] <= p[0] + 1e-9), "{apart:?}");
                assert!((apart[4] - SNR).abs() < 1e-9, "{apart:?}");
                for (noise, signal) in c.levels() {
                    assert!(noise > LOW && signal < HIGH - 6.0, "{noise} {signal}");
                }
            }
        }
    }

    // mutation：換了不寫差多少、重開掉選擇 → 紅
    #[test]
    fn 換了寫差幾_重開接回() {
        let mut m = Math::new("chain", &json!({"order": "lna", "gain": 15})).unwrap();
        assert_eq!(m.parts()[0].lines[0].value, "4.82 dB");
        m.set("order", 1.0);
        assert_eq!(m.parts()[0].lines[0].value, "10.47 dB（多 5.6 dB）");
        m.set("order", 1.0);
        assert_eq!(m.parts()[0].lines[0].value, "10.47 dB（多 5.6 dB）");
        m.set("gain", 2.0);
        assert!(m.seen()[0] == "混頻器在前、LNA 增益 25 dB");
        super::super::tests::clean(&m, 1);
        let mut again = Math::new("chain", &json!({})).unwrap();
        again.load(&m.save());
        assert_eq!(again.seen()[0], m.seen()[0]);
    }

    // mutation：窄螢幕字出界或疊在一起 → 紅
    #[test]
    fn 字在畫面裡_不互相疊() {
        for first in [true, false] {
            for gain in GAINS {
                let mut c = Chain::new(&json!({ "gain": gain }));
                c.lna_first = first;
                for w in [328.0, 639.0, 640.0, 800.0] {
                    let out = c.prims(0, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                    super::super::tests::apart(&out, w, c.height(0, w));
                }
            }
        }
    }
}
