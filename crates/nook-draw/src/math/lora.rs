//! LoRA（lora-1）：原本的 W 鎖住，只學兩條小矩陣 B、A。要學幾個、佔幾成；
//! 真的模型訓練時各要多少記憶體；α/r 除與不除，改變量差多少。全部是算得出來的，不用 `params`。
use super::*;

const DS: [u64; 7] = [256, 512, 768, 1024, 2048, 4096, 8192];
const R_MAX_POW: u32 = 8;
const SHAPE_H: f64 = 190.0;
const MEM_H: f64 = 150.0;
const SCALE_H: f64 = 152.0;
const SCALES: [&str; 2] = ["有除（α/r）", "沒除（α）"];

/// (名字, 全部參數, 寬, 層數)
const MODELS: [(&str, u64, u64, u64); 2] = [
    ("124M", 124_439_808, 768, 12),
    ("355M", 354_823_168, 1024, 24),
];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Lora {
    d: usize,
    /// r 是 2 的幾次方
    r: u32,
    alpha: f64,
    model: usize,
    /// 0 有除、1 沒除
    scale: usize,
}

/// 每個線性層（每層 Q、K、V、輸出和前饋兩個）加分類頭，各掛一組 B、A
fn adapters(model: usize, r: u64) -> u64 {
    let (_, _, width, blocks) = MODELS[model];
    r * (18 * width * blocks + width + 2)
}

/// 訓練時的 (權重, 梯度, AdamW 兩份狀態) 位元組；不含中間結果
fn bytes(all: u64, learned: u64) -> [u64; 3] {
    [all * 4, learned * 4, learned * 8]
}

fn gib(b: u64) -> String {
    format!("{:.2} GiB", b as f64 / (1u64 << 30) as f64)
}

impl Lora {
    pub(super) fn new() -> Lora {
        Lora {
            d: 3,
            r: 3,
            alpha: 8.0,
            model: 0,
            scale: 0,
        }
    }

    fn d(&self) -> u64 {
        DS[self.d]
    }

    fn rank(&self) -> u64 {
        1 << self.r
    }

    fn share(&self) -> f64 {
        200.0 * self.rank() as f64 / self.d() as f64
    }

    /// 全部都學、LoRA 各自的 (權重, 梯度, 優化器)
    fn memory(&self) -> [[u64; 3]; 2] {
        let all = MODELS[self.model].1;
        let small = adapters(self.model, self.rank());
        [bytes(all, all), bytes(all + small, small)]
    }

    /// (有除, 沒除)：每個方向推的力氣一樣大時，改變量是幾份
    fn change(&self) -> [f64; 2] {
        let r = self.rank() as f64;
        [self.alpha / r * r, self.alpha * r]
    }

    fn draw_shapes(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        // 寬度是示意：r 越大越粗，不照比例（照比例 16 對 4096 看不到）
        let thick = 8.0 + 3.5 * f64::from(self.r);
        let side = ((w - 2.0 * thick - 48.0) / 2.0).clamp(60.0, 150.0);
        let top = 30.0;
        let total = 2.0 * side + thick + 36.0;
        let x0 = ((w - total) / 2.0).max(2.0);
        fill(out, x0, top, side, side, mix(c.c.bg, c.c.muted, 0.35));
        frame(out, x0, top, side, side, c.c.muted);
        let mid = top + side / 2.0;
        text(
            out,
            "W 鎖住",
            x0 + side / 2.0,
            mid,
            c.c.fg,
            TextAlign::Center,
        );
        let plus = x0 + side + 12.0;
        text(out, "＋", plus, mid, c.c.fg, TextAlign::Center);
        let bx = plus + 12.0;
        fill(out, bx, top, thick, side, c.c.accent);
        let ax = bx + thick + 12.0;
        fill(out, ax, top, side, thick, c.z);
        text(
            out,
            "B",
            bx + thick / 2.0,
            top - 12.0,
            c.c.accent,
            TextAlign::Center,
        );
        text(
            out,
            "A",
            ax + side / 2.0,
            top - 12.0,
            c.z,
            TextAlign::Center,
        );
        let d = self.d();
        let y = top + side + 14.0;
        let said = format!("{d}×{d}");
        text(out, said, x0 + side / 2.0, y, c.c.muted, TextAlign::Center);
        let said = format!("{d}×{r}　{r}×{d}", r = self.rank());
        let x = (bx + (thick + 12.0 + side) / 2.0).min(w - 70.0);
        text(out, said, x, y, c.c.muted, TextAlign::Center);
    }

    fn draw_memory(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let colors = [c.c.muted, c.c.accent, c.z];
        for (i, name) in ["權重", "梯度", "優化器"].into_iter().enumerate() {
            let x = 2.0 + i as f64 * 74.0;
            fill(out, x, 6.0, 12.0, 12.0, colors[i]);
            text(out, name, x + 17.0, 12.0, c.c.fg, TextAlign::Left);
        }
        let both = self.memory();
        let most = both[0].iter().sum::<u64>().max(1) as f64;
        for (i, parts) in both.into_iter().enumerate() {
            let top = 34.0 + i as f64 * 56.0;
            let name = ["全部都學", "LoRA"][i];
            text(out, name, 2.0, top + 8.0, c.c.fg, TextAlign::Left);
            let total = gib(parts.iter().sum());
            text(out, total, w - 2.0, top + 8.0, c.c.fg, TextAlign::Right);
            let mut x = 2.0;
            for (b, color) in parts.into_iter().zip(colors) {
                let width = (w - 4.0) * b as f64 / most;
                fill(out, x, top + 20.0, width, 20.0, color);
                x += width;
            }
        }
    }

    fn draw_scale(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let both = self.change();
        // 1 到 256 倍差太多，用倍數尺：α 份是一截，每多一倍多一截
        let marks = f64::from(R_MAX_POW + 1);
        let said = "假設每個方向推的力氣一樣大";
        text(out, said, 2.0, 120.0, c.c.muted, TextAlign::Left);
        text(
            out,
            "長條每多一截＝多一倍",
            2.0,
            138.0,
            c.c.muted,
            TextAlign::Left,
        );
        for (i, v) in both.into_iter().enumerate() {
            let top = i as f64 * 52.0 + 6.0;
            let on = i == self.scale;
            text(out, SCALES[i], 2.0, top + 8.0, c.c.fg, TextAlign::Left);
            let said = format!("{} 份", num(v, 2));
            text(out, said, w - 2.0, top + 8.0, c.c.fg, TextAlign::Right);
            let color = if on { c.c.accent } else { c.c.muted };
            fill(
                out,
                2.0,
                top + 20.0,
                (w - 4.0) * ((v / self.alpha).log2() + 1.0) / marks,
                18.0,
                color,
            );
            for k in 1..=R_MAX_POW {
                let x = 2.0 + (w - 4.0) * f64::from(k) / marks;
                segment(out, (x, top + 20.0), (x, top + 38.0), c.c.line, 1.0, false);
            }
            if on {
                frame_w(out, 2.0, top + 20.0, w - 4.0, 18.0, c.c.fg, 1.5);
            }
        }
    }
}

impl Panel for Lora {
    fn parts(&self) -> Vec<Part> {
        // 三段各一支 r 的滑桿：key 不同、值同一個
        let r = |key: &str| Knob::Slide {
            key: key.into(),
            label: "r（小矩陣的寬）".into(),
            lo: 0.0,
            hi: f64::from(R_MAX_POW),
            step: 1.0,
            v: f64::from(self.r),
            text: self.rank().to_string(),
        };
        let pick = |key: &str, label: &str, options: Vec<String>, at: usize| Knob::Pick {
            key: key.into(),
            label: label.into(),
            options,
            at,
        };
        let d = self.d();
        let learned = 2 * d * self.rank();
        let [full, small] = self.memory().map(|m| m.iter().sum::<u64>());
        let [with, without] = self.change();
        let share = format!("{}%", num(self.share(), 2));
        let share = if learned > d * d {
            format!("{share}（比整張還多）")
        } else {
            share
        };
        vec![
            Part {
                knobs: vec![
                    Knob::Slide {
                        key: "d".into(),
                        label: "d（W 的邊長）".into(),
                        lo: 0.0,
                        hi: (DS.len() - 1) as f64,
                        step: 1.0,
                        v: self.d as f64,
                        text: d.to_string(),
                    },
                    r("r"),
                ],
                lines: vec![
                    line("整張 W 的數字", commas(d * d), Tone::Plain),
                    line("B＋A 要學", commas(learned), Tone::Plain),
                    line(
                        "佔整張",
                        share,
                        if learned < d * d {
                            Tone::Good
                        } else {
                            Tone::Bad
                        },
                    ),
                ],
            },
            Part {
                knobs: vec![
                    pick(
                        "model",
                        "哪個模型",
                        MODELS.iter().map(|m| m.0.to_string()).collect(),
                        self.model,
                    ),
                    r("r2"),
                ],
                lines: vec![
                    line(
                        "LoRA 要學",
                        commas(adapters(self.model, self.rank())),
                        Tone::Plain,
                    ),
                    line("全部都學", gib(full), Tone::Plain),
                    line("LoRA", gib(small), Tone::Good),
                    line("沒算", "中間結果（激活值）", Tone::Plain),
                ],
            },
            Part {
                knobs: vec![
                    Knob::Slide {
                        key: "alpha".into(),
                        label: "α".into(),
                        lo: 1.0,
                        hi: 64.0,
                        step: 1.0,
                        v: self.alpha,
                        text: num(self.alpha, 0),
                    },
                    r("r3"),
                    pick(
                        "scale",
                        "用哪個",
                        SCALES.iter().map(|s| s.to_string()).collect(),
                        self.scale,
                    ),
                ],
                lines: vec![
                    line("有除：(α/r)×r", format!("{} 份", num(with, 2)), Tone::Plain),
                    line("沒除：α×r", format!("{} 份", num(without, 2)), Tone::Plain),
                    line("假設", "每個方向推的力氣一樣大", Tone::Plain),
                ],
            },
        ]
    }

    fn height(&self, part: usize, _w: f64) -> f64 {
        match part {
            0 => SHAPE_H + 16.0,
            1 => MEM_H,
            _ => SCALE_H,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => self.draw_shapes(w, c, &mut out),
            1 => self.draw_memory(w, c, &mut out),
            2 => self.draw_scale(w, c, &mut out),
            _ => {}
        }
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        if !v.is_finite() {
            return;
        }
        let at = |hi: usize| (v.round().max(0.0) as usize).min(hi);
        match key {
            "d" => self.d = at(DS.len() - 1),
            "r" | "r2" | "r3" => self.r = at(R_MAX_POW as usize) as u32,
            "alpha" => self.alpha = v.round().clamp(1.0, 64.0),
            "model" => self.model = at(MODELS.len() - 1),
            "scale" => self.scale = at(1),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"d": self.d, "r": self.r, "alpha": self.alpha, "model": self.model, "scale": self.scale})
    }

    fn load(&mut self, v: &Value) {
        for key in ["d", "r", "alpha", "model", "scale"] {
            if let Some(x) = v[key].as_f64() {
                self.set(key, x);
            }
        }
    }

    fn seen(&self) -> Vec<String> {
        let d = self.d();
        let [full, small] = self.memory().map(|m| m.iter().sum::<u64>());
        let [with, without] = self.change();
        vec![
            format!(
                "d＝{d}、r＝{}：B＋A 要學 {} 個，佔 W 的 {}%",
                self.rank(),
                commas(2 * d * self.rank()),
                num(self.share(), 2)
            ),
            format!(
                "{}：全部都學 {}，LoRA {}（要學 {} 個）",
                MODELS[self.model].0,
                gib(full),
                gib(small),
                commas(adapters(self.model, self.rank()))
            ),
            format!(
                "α＝{}，現在{}；假設每個方向推的力氣一樣大：有除 {} 份、沒除 {} 份",
                num(self.alpha, 0),
                SCALES[self.scale],
                num(with, 2),
                num(without, 2)
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::clean;
    use super::*;

    fn values(m: &Math, part: usize) -> Vec<String> {
        m.parts()[part]
            .lines
            .iter()
            .map(|l| l.value.clone())
            .collect()
    }

    fn new() -> Math {
        Math::new("lora", &Value::Null).unwrap()
    }

    #[test]
    fn quiz_numbers() {
        let mut m = new();
        // 打開時不是題目那組
        assert_eq!(values(&m, 0), ["1,048,576", "16,384", "1.56%"]);
        m.set("d", 5.0);
        m.set("r", 4.0);
        assert_eq!(values(&m, 0), ["16,777,216", "131,072", "0.78%"]);
        assert_eq!(values(&m, 1)[0], "2,666,528");
        m.set("model", 1.0);
        assert_eq!(values(&m, 1)[1], "5.29 GiB");
    }

    #[test]
    fn dividing_stays_and_not_dividing_grows() {
        let mut m = new();
        m.set("r3", 0.0);
        assert_eq!(values(&m, 2)[..2], ["8 份", "8 份"]);
        m.set("r3", 4.0);
        assert_eq!(values(&m, 2)[..2], ["8 份", "128 份"]);
    }

    #[test]
    fn every_extreme_draws_and_state_returns() {
        let mut m = new();
        m.set("d", -3.0);
        m.set("r", 99.0);
        assert!(values(&m, 0)[2].ends_with("（比整張還多）"));
        m.set("alpha", 999.0);
        m.set("scale", 1.0);
        clean(&m, 3);
        let mut n = new();
        n.load(&m.save());
        assert_eq!(n.save(), m.save());
        n.load(&json!({"d": "x"}));
        assert_eq!(n.save(), m.save());
    }
}
