//! 浮點精度（math-25）：一個數放進 FP32、FP16、BF16、FP8 E4M3 之後變成多少，旁邊兩個放得下的數是誰。
use super::inference::{index, press, saved};
use super::*;

struct Format {
    name: &'static str,
    exp: i32,
    mant: i32,
    /// 最大的有限值
    max: f64,
    /// 超過最大值變無限大；沒有無限大的停在最大
    inf: bool,
}

const FORMATS: [Format; 4] = [
    Format {
        name: "FP32",
        exp: 8,
        mant: 23,
        max: f32::MAX as f64,
        inf: true,
    },
    Format {
        name: "FP16",
        exp: 5,
        mant: 10,
        max: 65504.0,
        inf: true,
    },
    Format {
        name: "BF16",
        exp: 8,
        mant: 7,
        // (2 − 2⁻⁷)×2¹²⁷
        max: 3.389_531_389_251_535_5e38,
        inf: true,
    },
    // E4M3（OCP）：沒有無限大，最大 448
    Format {
        name: "FP8",
        exp: 4,
        mant: 3,
        max: 448.0,
        inf: false,
    },
];
const HEIGHT: f64 = 216.0;

impl Format {
    /// 在 `x`（>0）附近兩個放得下的數相差多少
    fn step(&self, x: f64) -> f64 {
        let low = 2 - (1 << (self.exp - 1));
        // log2 在 2 的次方邊上可能差一，用位元取
        let e = ((x.to_bits() >> 52) as i32 - 1023).max(low);
        2f64.powi(e - self.mant)
    }

    /// 四捨六入五取偶；超過最大值回 None（無限大），沒有無限大的格式停在最大
    fn round(&self, x: f64) -> Option<f64> {
        let q = self.step(x);
        let r = (x / q).round_ties_even() * q;
        if r <= self.max {
            Some(r)
        } else {
            (!self.inf).then_some(self.max)
        }
    }

    fn around(&self, x: f64) -> (f64, f64) {
        let q = self.step(x);
        let (lo, hi) = ((x / q).floor() * q, (x / q).ceil() * q);
        if lo < hi {
            (lo, hi)
        } else {
            (x - self.step(x * (1.0 - 1e-12)), x + q)
        }
    }
}

/// 九位有效數字；很大很小用科學記號
fn show(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    if !(1e-4..1e7).contains(&v.abs()) {
        let s = format!("{v:.8e}");
        let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
        let m = m.trim_end_matches('0').trim_end_matches('.');
        return format!("{m}e{e}");
    }
    let whole = v.abs().log10().floor().max(0.0) as usize;
    num(v, 9usize.saturating_sub(whole))
}

/// 很小的差不寫成 0
fn percent(v: f64) -> String {
    if v > 0.0 && v < 1e-4 {
        format!("{v:.1e}%")
    } else {
        format!("{}%", num(v, 4))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Bits {
    x: f64,
    format: usize,
}

impl Bits {
    pub(super) fn new() -> Self {
        Self {
            x: 1.003,
            format: 2,
        }
    }

    fn format(&self) -> &'static Format {
        &FORMATS[self.format]
    }

    fn stored(&self) -> String {
        match self.format().round(self.x) {
            None => "無限大".into(),
            Some(r) => show(r),
        }
    }

    fn readout(&self) -> Vec<Line> {
        let f = self.format();
        let r = f.round(self.x);
        let tone = match r {
            Some(r) if r == self.x => Tone::Good,
            Some(r) if r != 0.0 => Tone::Plain,
            _ => Tone::Bad,
        };
        let off = r.map_or_else(
            || format!("超過最大的 {}", show(f.max)),
            |r| percent((r - self.x).abs() / self.x * 100.0),
        );
        vec![
            line("你給的數", show(self.x), Tone::Plain),
            line(format!("{} 存成", f.name).as_str(), self.stored(), tone),
            line("差", off, tone),
        ]
    }
}

impl Panel for Bits {
    fn parts(&self) -> Vec<Part> {
        vec![Part {
            knobs: vec![
                Knob::Slide {
                    key: "lg".into(),
                    label: "數".into(),
                    lo: -9.0,
                    hi: 5.0,
                    step: 0.01,
                    v: self.x.log10(),
                    text: show(self.x),
                },
                Knob::Pick {
                    key: "format".into(),
                    label: "格式".into(),
                    options: FORMATS.iter().map(|f| f.name.to_string()).collect(),
                    at: self.format,
                },
                press("one", "1＋0.003"),
                press("tiny", "1e-8"),
            ],
            lines: self.readout(),
        }]
    }

    fn height(&self, _part: usize, _w: f64) -> f64 {
        HEIGHT
    }

    fn prims(&self, _part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let f = self.format();
        let (lo, hi) = f.around(self.x);
        let r = f.round(self.x);
        let (left, right, y) = (56.0, w - 56.0, 52.0);
        text(
            &mut out,
            format!("{}：旁邊兩個放得下的數", f.name),
            10.0,
            14.0,
            c.c.muted,
            TextAlign::Left,
        );
        segment(&mut out, (left, y), (right, y), c.c.line, 2.0, false);
        let at = |v: f64| left + (right - left) * ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
        for v in [lo, hi] {
            let picked = r == Some(v);
            let color = if picked { c.c.accent } else { c.c.muted };
            dot_at(&mut out, at(v), y, if picked { 7.0 } else { 4.0 }, color);
        }
        text(&mut out, show(lo), 10.0, y + 22.0, c.c.fg, TextAlign::Left);
        text(
            &mut out,
            show(hi),
            w - 10.0,
            y + 22.0,
            c.c.fg,
            TextAlign::Right,
        );
        let x = at(self.x);
        segment(&mut out, (x, y - 12.0), (x, y + 8.0), c.c.fg, 2.0, false);
        text(
            &mut out,
            "你給的",
            x.clamp(60.0, w - 60.0),
            y - 22.0,
            c.c.fg,
            TextAlign::Center,
        );
        // 不同大小附近的間距
        text(
            &mut out,
            "一格多大（兩個放得下的數的距離）",
            10.0,
            108.0,
            c.c.muted,
            TextAlign::Left,
        );
        for (i, near) in [0.001, 1.0, 100.0, self.x].into_iter().enumerate() {
            let row = 132.0 + i as f64 * 22.0;
            let name = if i == 3 {
                "你給的數附近".into()
            } else {
                format!("{} 附近", show(near))
            };
            let color = if i == 3 { c.c.fg } else { c.c.muted };
            text(&mut out, name, 10.0, row, color, TextAlign::Left);
            let value = if near > f.max {
                "超出範圍".into()
            } else {
                show(f.step(near))
            };
            text(&mut out, value, w - 10.0, row, color, TextAlign::Right);
        }
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "lg" => {
                let lg = (v.clamp(-9.0, 5.0) * 100.0).round() / 100.0;
                self.x = 10f64.powf(lg);
            }
            "format" => self.format = index(v, 3),
            "one" => self.x = 1.003,
            "tiny" => self.x = 1e-8,
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"x": self.x, "format": self.format})
    }

    fn load(&mut self, v: &Value) {
        if let Some(x) = v["x"].as_f64().filter(|x| (1e-9..=1e5).contains(x)) {
            self.x = x;
        }
        self.format = saved(v, "format", 2, 3);
    }

    fn seen(&self) -> Vec<String> {
        let (lo, hi) = self.format().around(self.x);
        let mut out: Vec<String> = self
            .readout()
            .iter()
            .map(|l| format!("{} {}", l.label, l.value))
            .collect();
        out.push(format!("旁邊放得下的是 {} 和 {}", show(lo), show(hi)));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // mutation：五一律進位、次正規數沒做、E4M3 當 IEEE → 紅
    #[test]
    fn 課裡那幾個數() {
        let [_, fp16, bf16, fp8] = &FORMATS;
        assert_eq!(bf16.round(1.003), Some(1.0));
        assert_eq!(fp16.round(1e-8), Some(0.0));
        assert_eq!(bf16.round(1.0 + 2f64.powi(-8)), Some(1.0));
        assert_eq!(
            bf16.round(1.0 + 3.0 * 2f64.powi(-8)),
            Some(1.0 + 2f64.powi(-6))
        );
        assert_eq!(fp8.round(448.0), Some(448.0));
        assert_eq!(fp8.round(70000.0), Some(448.0));
        assert_eq!(fp16.round(70000.0), None);
        assert_eq!(fp16.round(65504.0), Some(65504.0));
        let mut b = Bits::new();
        b.set("lg", 5.0);
        b.set("format", 1.0);
        assert_eq!(b.readout()[1].value, "無限大");
        b.set("format", 0.0);
        b.set("one", 0.0);
        assert!(b.readout()[2].value != "0%");
        let (lo, hi) = FORMATS[0].around(1e-8);
        assert!(show(lo) != show(hi));
        assert_eq!(fp8.step(1e-8), 2f64.powi(-9));
        assert_eq!(
            fp16.around(1.0),
            (1.0 - 2f64.powi(-11), 1.0 + 2f64.powi(-10))
        );
        for x in [0.1f64, 1.003, 3.7e4] {
            assert_eq!(FORMATS[0].round(x), Some(f64::from(x as f32)));
        }
        let mut m = Math::new("bits", &json!({})).unwrap();
        for f in 0..4 {
            m.set("format", f64::from(f));
            for lg in [-9.0, -4.0, 0.0, 2.7, 5.0] {
                m.set("lg", lg);
                super::super::tests::clean(&m, 1);
            }
        }
        m.set("tiny", 0.0);
        m.set("format", 1.0);
        assert_eq!(m.parts()[0].lines[1].value, "0");
        let mut again = Math::new("bits", &json!({})).unwrap();
        again.load(&m.save());
        assert_eq!(again, m);
    }
}
