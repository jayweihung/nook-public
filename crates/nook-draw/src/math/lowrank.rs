//! 低秩（math-23）：一張 32×32 小圖只用 k 個方向拼回來、奇異值長條、要存幾個數。
//! 圖從 `params.pics`（`[{name, rows: 32 列、每列 32 個十六進位字}]`）來；沒給就用示範圖。
//! 每格 v（0 暗到 15 亮）換成 (v−7.5)÷7.5 才分解，不扣平均：中間灰是 0。
use super::sample::lot;
use super::*;

const N: usize = 32;
const PICS_MAX: usize = 6;
const BARS_H: f64 = 170.0;
const STORE_H: f64 = 108.0;
const GAP: f64 = 12.0;
const TITLE: f64 = 22.0;

/// 一欄一條向量
type Cols = Vec<[f64; N]>;

#[derive(Clone, Debug, PartialEq)]
struct Pic {
    name: String,
    /// 原圖每格 0 到 15，一列一列
    raw: Vec<u8>,
    /// 奇異值由大到小
    sigma: [f64; N],
    /// 第 i 個方向：A·vᵢ 和 vᵢ
    av: Cols,
    v: Cols,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Lowrank {
    pics: Vec<Pic>,
    pic: usize,
    k: usize,
}

fn dot(a: &[f64; N], b: &[f64; N]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// 單邊 Jacobi：把欄兩兩轉到互相垂直。回（奇異值、A·V、V），由大到小
fn svd(a: &Cols) -> ([f64; N], Cols, Cols) {
    let mut av = a.clone();
    let mut v: Cols = (0..N)
        .map(|i| std::array::from_fn(|j| f64::from(u8::from(i == j))))
        .collect();
    for _ in 0..60 {
        let mut turned = false;
        for p in 0..N - 1 {
            for q in p + 1..N {
                let (aa, bb, ab) = (
                    dot(&av[p], &av[p]),
                    dot(&av[q], &av[q]),
                    dot(&av[p], &av[q]),
                );
                if ab.abs() <= 1e-12 * (aa * bb).sqrt() || ab.abs() < 1e-18 {
                    continue;
                }
                turned = true;
                let z = (bb - aa) / (2.0 * ab);
                let t = z.signum() / (z.abs() + (1.0 + z * z).sqrt());
                let c = 1.0 / (1.0 + t * t).sqrt();
                let s = c * t;
                for m in [&mut av, &mut v] {
                    for i in 0..N {
                        let (x, y) = (m[p][i], m[q][i]);
                        m[p][i] = c * x - s * y;
                        m[q][i] = s * x + c * y;
                    }
                }
            }
        }
        if !turned {
            break;
        }
    }
    let norm: Vec<f64> = av.iter().map(|c| dot(c, c).sqrt()).collect();
    let mut order: Vec<usize> = (0..N).collect();
    order.sort_by(|&i, &j| norm[j].total_cmp(&norm[i]));
    (
        std::array::from_fn(|i| norm[order[i]]),
        order.iter().map(|&i| av[i]).collect(),
        order.iter().map(|&i| v[i]).collect(),
    )
}

/// 前 k 個 σ² 占全部的幾成；整張是 0 → 1
fn energy(sigma: &[f64], k: usize) -> f64 {
    let all: f64 = sigma.iter().map(|s| s * s).sum();
    let kept: f64 = sigma.iter().take(k).map(|s| s * s).sum();
    if all > 0.0 {
        (kept / all).min(1.0)
    } else {
        1.0
    }
}

/// 丟掉的 σ² 開根號＝拼回來和原圖差多少
fn error(sigma: &[f64], k: usize) -> f64 {
    sigma.iter().skip(k).map(|s| s * s).sum::<f64>().sqrt()
}

impl Pic {
    fn new(name: &str, raw: Vec<u8>) -> Pic {
        let a: Cols = (0..N)
            .map(|x| std::array::from_fn(|y| (f64::from(raw[y * N + x]) - 7.5) / 7.5))
            .collect();
        let (sigma, av, v) = svd(&a);
        Pic {
            name: name.into(),
            raw,
            sigma,
            av,
            v,
        }
    }

    fn parse(value: &Value) -> Option<Pic> {
        let name = value["name"].as_str()?;
        let rows = value["rows"].as_array().filter(|r| r.len() == N)?;
        let mut raw = Vec::with_capacity(N * N);
        for row in rows {
            let row = row.as_str()?;
            let cells: Vec<u8> = row
                .chars()
                .map(|c| c.to_digit(16).map(|d| d as u8))
                .collect::<Option<_>>()?;
            if cells.len() != N {
                return None;
            }
            raw.extend(cells);
        }
        Some(Pic::new(name, raw))
    }

    /// 只用前 k 個方向拼回來的那張（0 到 15）
    fn rebuilt(&self, k: usize) -> Vec<f64> {
        (0..N * N)
            .map(|at| {
                let (y, x) = (at / N, at % N);
                let v: f64 = (0..k).map(|i| self.av[i][y] * self.v[i][x]).sum();
                (v * 7.5 + 7.5).clamp(0.0, 15.0)
            })
            .collect()
    }
}

/// 示範圖：格子布、月亮、亂數
fn demo() -> Vec<Pic> {
    const BAND: [u8; 16] = [3, 3, 3, 3, 0, 0, 5, 5, 0, 0, 3, 3, 3, 3, 7, 7];
    let make = |name: &str, f: &dyn Fn(usize, usize) -> u8| {
        Pic::new(name, (0..N * N).map(|at| f(at / N, at % N)).collect())
    };
    let far =
        |i: usize, j: usize, ci: f64, cj: f64| (i as f64 - ci).powi(2) + (j as f64 - cj).powi(2);
    vec![
        make("格子布", &|i, j| BAND[i % 16] + BAND[j % 16]),
        make("月亮", &|i, j| {
            if far(i, j, 15.5, 15.5) > 169.0 {
                2
            } else if far(i, j, 13.0, 20.0) > 100.0 {
                13
            } else {
                5
            }
        }),
        make("亂數", &|i, j| {
            (lot(0x1210_d000, (i * N + j) as u64) * 16.0) as u8
        }),
    ]
}

/// 0 黑 15 白，不跟著主題換
fn grey(v: f64) -> u32 {
    let g = (v / 15.0 * 255.0).round().clamp(0.0, 255.0) as u32;
    g << 16 | g << 8 | g
}

impl Lowrank {
    pub(super) fn new(params: &Value) -> Option<Lowrank> {
        let given = &params["pics"];
        let pics = if given.is_null() {
            demo()
        } else {
            let list = given
                .as_array()
                .filter(|l| (1..=PICS_MAX).contains(&l.len()))?;
            list.iter().map(Pic::parse).collect::<Option<_>>()?
        };
        Some(Lowrank { pics, pic: 0, k: 1 })
    }

    fn now(&self) -> &Pic {
        &self.pics[self.pic]
    }

    /// 兩張圖並排，每格幾像素
    fn cell(w: f64) -> f64 {
        ((w - GAP) / 2.0 / N as f64).clamp(1.0, 7.0).floor()
    }

    fn draw_pics(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let cell = Self::cell(w);
        let side = cell * N as f64;
        let x0 = ((w - 2.0 * side - GAP) / 2.0).max(0.0);
        let pic = self.now();
        let original: Vec<f64> = pic.raw.iter().map(|&v| f64::from(v)).collect();
        let name = format!("留 {} 個方向", self.k);
        for (i, (title, cells)) in [("原圖", original), (name.as_str(), pic.rebuilt(self.k))]
            .into_iter()
            .enumerate()
        {
            let left = x0 + i as f64 * (side + GAP);
            text(
                out,
                title,
                left + side / 2.0,
                10.0,
                c.c.fg,
                TextAlign::Center,
            );
            for (at, v) in cells.into_iter().enumerate() {
                let (y, x) = (at / N, at % N);
                fill(
                    out,
                    left + x as f64 * cell,
                    TITLE + y as f64 * cell,
                    cell,
                    cell,
                    grey(v),
                );
            }
            frame(out, left, TITLE, side, side, c.c.line);
        }
    }

    fn draw_bars(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let sigma = &self.now().sigma;
        let most = sigma[0].max(1e-9);
        let step = (w - 4.0) / N as f64;
        let base = BARS_H - 26.0;
        segment(out, (2.0, base), (w - 2.0, base), c.c.line, 1.0, false);
        for (i, &s) in sigma.iter().enumerate() {
            let x = 2.0 + i as f64 * step;
            let tall = (base - 24.0) * s / most;
            let color = if i < self.k { c.c.accent } else { c.c.muted };
            fill(
                out,
                x + 1.0,
                base - tall,
                (step - 2.0).max(1.0),
                tall,
                color,
            );
        }
        // 留到哪：分界線，不只靠顏色
        let x = 2.0 + self.k as f64 * step;
        segment(out, (x, 20.0), (x, base), c.c.fg, 1.5, true);
        let said = format!("虛線左邊＝留下的 {} 個", self.k);
        text(out, said, 2.0, 10.0, c.c.fg, TextAlign::Left);
        let y = BARS_H - 12.0;
        text(out, "第 1 個", 2.0, y, c.c.muted, TextAlign::Left);
        text(out, "第 32 個", w - 2.0, y, c.c.muted, TextAlign::Right);
    }

    fn draw_store(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let need = self.k * (2 * N + 1);
        // 尺固定：k 拉到底也放得下
        let most = (N * (2 * N + 1)) as f64;
        for (i, (name, n)) in [("原圖", N * N), ("低秩要存", need)]
            .into_iter()
            .enumerate()
        {
            let top = i as f64 * 52.0 + 4.0;
            text(out, name, 2.0, top + 8.0, c.c.fg, TextAlign::Left);
            text(
                out,
                format!("{n} 個數"),
                w - 2.0,
                top + 8.0,
                c.c.fg,
                TextAlign::Right,
            );
            let color = match i {
                0 => c.c.muted,
                _ if need > N * N => c.x,
                _ => c.c.accent,
            };
            fill(
                out,
                2.0,
                top + 20.0,
                (w - 4.0) * n as f64 / most,
                18.0,
                color,
            );
        }
        // 原圖那麼多是到這裡
        let x = 2.0 + (w - 4.0) * (N * N) as f64 / most;
        segment(out, (x, 24.0), (x, STORE_H - 10.0), c.c.fg, 1.5, true);
    }
}

impl Panel for Lowrank {
    fn parts(&self) -> Vec<Part> {
        // 三段各一支 k 的滑桿：key 不同、值同一個
        let k = |key: &str| Knob::Slide {
            key: key.into(),
            label: "k（留幾個方向）".into(),
            lo: 1.0,
            hi: N as f64,
            step: 1.0,
            v: self.k as f64,
            text: self.k.to_string(),
        };
        let pic = || Knob::Pick {
            key: "pic".into(),
            label: "哪張圖".into(),
            options: self.pics.iter().map(|p| p.name.clone()).collect(),
            at: self.pic,
        };
        let sigma = &self.now().sigma;
        let kept = format!("{}%", num(100.0 * energy(sigma, self.k), 1));
        let need = self.k * (2 * N + 1);
        vec![
            Part {
                knobs: vec![pic(), k("k")],
                lines: vec![
                    line("留下的能量", kept.clone(), Tone::Plain),
                    line("和原圖的誤差", num(error(sigma, self.k), 3), Tone::Plain),
                ],
            },
            Part {
                knobs: vec![pic(), k("k2")],
                lines: vec![
                    line("留下的能量", kept, Tone::Plain),
                    line("第 k 個奇異值", num(sigma[self.k - 1], 3), Tone::Plain),
                ],
            },
            Part {
                knobs: vec![k("k3")],
                lines: vec![line(
                    "k×(32＋32＋1)",
                    if need > N * N {
                        format!("{need}（比原圖的 1024 還多）")
                    } else {
                        format!("{need}（原圖 1024）")
                    },
                    if need > N * N { Tone::Bad } else { Tone::Good },
                )],
            },
        ]
    }

    fn height(&self, part: usize, w: f64) -> f64 {
        match part {
            0 => TITLE + Self::cell(w) * N as f64 + 2.0,
            1 => BARS_H,
            _ => STORE_H,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => self.draw_pics(w, c, &mut out),
            1 => self.draw_bars(w, c, &mut out),
            2 => self.draw_store(w, c, &mut out),
            _ => {}
        }
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        if !v.is_finite() {
            return;
        }
        let v = v.round().max(0.0) as usize;
        match key {
            "k" | "k2" | "k3" => self.k = v.clamp(1, N),
            "pic" => self.pic = v.min(self.pics.len() - 1),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"pic": self.pic, "k": self.k})
    }

    fn load(&mut self, v: &Value) {
        for key in ["pic", "k"] {
            if let Some(x) = v[key].as_f64() {
                self.set(key, x);
            }
        }
    }

    fn seen(&self) -> Vec<String> {
        let sigma = &self.now().sigma;
        vec![
            format!(
                "圖「{}」留 {} 個方向：能量 {}%、誤差 {}",
                self.now().name,
                self.k,
                num(100.0 * energy(sigma, self.k), 1),
                num(error(sigma, self.k), 3)
            ),
            format!("要存 {} 個數，原圖 1024 個", self.k * (2 * N + 1)),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::clean;
    use super::*;

    fn pct(p: &Pic, k: usize) -> String {
        format!("{:.1}", 100.0 * energy(&p.sigma, k))
    }

    #[test]
    fn keep_one_of_five_three_one() {
        let s = [5.0, 3.0, 1.0];
        assert_eq!(format!("{:.1}", 100.0 * energy(&s, 1)), "71.4");
        assert_eq!(format!("{:.3}", error(&s, 1)), "3.162");
    }

    #[test]
    fn pictures_behave_like_the_lesson_says() {
        let pics = demo();
        // 格子布只有兩個方向
        assert_eq!(pct(&pics[0], 2), "100.0");
        assert!(energy(&pics[0].sigma, 1) < 0.99);
        // 亂數留 1 個方向很少
        assert!(energy(&pics[2].sigma, 1) < 0.2);
        // 全部留下＝原圖
        for p in &pics {
            let back = p.rebuilt(N);
            assert!(back
                .iter()
                .zip(&p.raw)
                .all(|(a, &b)| (a - f64::from(b)).abs() < 1e-6));
        }
    }

    #[test]
    fn opens_on_one_direction_and_keeps_state() {
        let mut m = Math::new("lowrank", &Value::Null).unwrap();
        assert_eq!(m.save(), json!({"pic": 0, "k": 1}));
        m.set("k3", 16.0);
        assert_eq!(m.parts()[2].lines[0].value, "1040（比原圖的 1024 還多）");
        m.set("k2", 99.0);
        m.set("pic", 9.0);
        clean(&m, 3);
        let mut n = Math::new("lowrank", &Value::Null).unwrap();
        n.load(&m.save());
        assert_eq!(n.save(), m.save());
    }

    #[test]
    fn pictures_from_params() {
        let row = "0f".repeat(16);
        let pic = json!({"name": "直條", "rows": vec![row; 32]});
        let m = Math::new("lowrank", &json!({"pics": [pic]})).unwrap();
        assert_eq!(m.parts()[0].lines[0].value, "100%");
        for bad in [
            json!({"pics": []}),
            json!({"pics": [{"name": "短", "rows": ["0"]}]}),
            json!({"pics": [{"name": "錯字", "rows": vec!["g".repeat(32); 32]}]}),
        ] {
            assert!(Math::new("lowrank", &bad).is_none(), "{bad}");
        }
    }
}
