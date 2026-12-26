//! 熵、交叉熵、KL（nat）、困惑度和 bits per byte（math-14）：6 根機率拖得動，兩個模型並排比。
use super::softmax::percent;
use super::*;

const N: usize = 6;
const WORDS: [&str; N] = ["飯", "麵", "書", "車", "花", "魚"];
const SIDE: f64 = 8.0;
const BASE: f64 = 186.0;
const TALL: f64 = 140.0;
const LOSS_HI: f64 = 8.0;
const BYTES_LO: f64 = 1.0;
const BYTES_HI: f64 = 6.0;

type Dist = [f64; N];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Entropy {
    /// 第一段那一組
    h: Dist,
    /// 第二段的兩組
    p: Dist,
    q: Dist,
    /// 第二段在調哪一組：0＝P、1＝Q
    who: usize,
    /// 第一、二段各點到哪一根
    sel: [usize; 2],
    loss: [f64; 2],
    bytes: [f64; 2],
    grab: Option<usize>,
}

/// 第 `i` 根設成 `v`，其他照原本的比例分掉剩下的（原本都是 0 就平分）
fn put(d: &mut Dist, i: usize, v: f64) {
    let v = ((v * 100.0).round() / 100.0).clamp(0.0, 1.0);
    let others: f64 = (0..N).filter(|&k| k != i).map(|k| d[k]).sum();
    for k in (0..N).filter(|&k| k != i) {
        d[k] = if others > 1e-12 {
            d[k] / others * (1.0 - v)
        } else {
            (1.0 - v) / (N - 1) as f64
        };
    }
    d[i] = v;
}

/// -Σ p ln q，只加 p 不是 0 的；q 是 0 而 p 不是 → None（無限大）
fn cross(p: &Dist, q: &Dist) -> Option<f64> {
    let mut sum = 0.0;
    for (&p, &q) in p.iter().zip(q) {
        if p > 1e-12 {
            if q <= 1e-12 {
                return None;
            }
            sum -= p * q.ln();
        }
    }
    // 只剩一根時是 -0
    Some(sum + 0.0)
}

/// 熵，單位 nat
fn entropy(p: &Dist) -> f64 {
    cross(p, p).unwrap_or(0.0)
}

fn bits(loss: f64) -> f64 {
    loss / std::f64::consts::LN_2
}

fn slot(w: f64) -> f64 {
    ((w - 2.0 * SIDE) / N as f64).max(1.0)
}

fn middle(w: f64, i: usize) -> f64 {
    SIDE + slot(w) * (i as f64 + 0.5)
}

fn column(w: f64, x: f64) -> Option<usize> {
    let i = ((x - SIDE) / slot(w)).floor();
    (0.0..N as f64).contains(&i).then_some(i as usize)
}

/// 第二段每一欄裡 P 在左、Q 在右
fn offset(w: f64, who: usize) -> f64 {
    let half = (slot(w) * 0.34).min(26.0);
    if who == 0 {
        -half / 2.0 - 1.0
    } else {
        half / 2.0 + 1.0
    }
}

impl Entropy {
    pub(super) fn new() -> Entropy {
        let h = [0.5, 0.25, 0.25, 0.0, 0.0, 0.0];
        Entropy {
            h,
            p: [0.5, 0.5, 0.0, 0.0, 0.0, 0.0],
            q: [0.9, 0.1, 0.0, 0.0, 0.0, 0.0],
            who: 1,
            sel: [0, 0],
            loss: [2.0, 1.5],
            bytes: [3.0, 2.0],
            grab: None,
        }
    }

    fn dist(&self, part: usize) -> &Dist {
        match (part, self.who) {
            (0, _) => &self.h,
            (_, 0) => &self.p,
            _ => &self.q,
        }
    }

    fn put(&mut self, part: usize, v: f64) {
        let i = self.sel[part.min(1)];
        let d = match (part, self.who) {
            (0, _) => &mut self.h,
            (_, 0) => &mut self.p,
            _ => &mut self.q,
        };
        put(d, i, v);
    }

    fn draw_one(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        text(
            out,
            "拖長條改機率（加起來一直是 100%）",
            SIDE,
            12.0,
            c.c.fg,
            TextAlign::Left,
        );
        segment(out, (SIDE, BASE), (w - SIDE, BASE), c.c.line, 1.0, false);
        let wide = (slot(w) * 0.6).min(44.0);
        for i in 0..N {
            let x = middle(w, i);
            let h = self.h[i] * TALL;
            let tone = mix(c.c.bg, c.c.accent, if i == self.sel[0] { 0.9 } else { 0.5 });
            fill(out, x - wide / 2.0, BASE - h, wide, h, tone);
            fill(out, x - wide / 2.0, BASE - h - 2.0, wide, 4.0, c.c.fg);
            let said = percent(self.h[i]);
            text(out, said, x, BASE - h - 12.0, c.c.fg, TextAlign::Center);
            text(out, WORDS[i], x, BASE + 14.0, c.c.fg, TextAlign::Center);
        }
    }

    fn draw_two(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let colors = [c.c.accent, c.z];
        for (who, name) in ["P（真的）", "Q（模型猜的）"].into_iter().enumerate() {
            let x = SIDE + 110.0 * who as f64;
            fill(out, x, 8.0, 14.0, 8.0, colors[who]);
            text(out, name, x + 20.0, 12.0, c.c.fg, TextAlign::Left);
        }
        segment(out, (SIDE, BASE), (w - SIDE, BASE), c.c.line, 1.0, false);
        let half = (slot(w) * 0.34).min(26.0);
        for i in 0..N {
            for (who, d) in [&self.p, &self.q].into_iter().enumerate() {
                let x = middle(w, i) + offset(w, who);
                let h = d[i] * TALL;
                fill(out, x - half / 2.0, BASE - h, half, h, colors[who]);
                fill(out, x - half / 2.0, BASE - h - 2.0, half, 4.0, colors[who]);
                if who == self.who && i == self.sel[1] {
                    let top = BASE - h - 3.0;
                    frame_w(
                        out,
                        x - half / 2.0 - 2.0,
                        top,
                        half + 4.0,
                        h + 4.0,
                        c.c.fg,
                        2.0,
                    );
                }
            }
            text(
                out,
                WORDS[i],
                middle(w, i),
                BASE + 14.0,
                c.c.fg,
                TextAlign::Center,
            );
        }
        // 選到那一欄兩根的值寫在下面，窄螢幕不會疊在一起
        let i = self.sel[1];
        let said = format!(
            "「{}」P＝{}　Q＝{}",
            WORDS[i],
            percent(self.p[i]),
            percent(self.q[i])
        );
        text(out, said, w / 2.0, BASE + 34.0, c.c.fg, TextAlign::Center);
    }

    fn draw_models(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let ppl = self.loss.map(f64::exp);
        let bpb: [f64; 2] = std::array::from_fn(|i| bits(self.loss[i]) / self.bytes[i]);
        let rows: [(&str, [f64; 2], usize); 3] = [
            ("loss（nat）", self.loss, 2),
            ("困惑度", ppl, 1),
            ("bits per byte", bpb, 3),
        ];
        let mut y = 14.0;
        for (name, v, digits) in rows {
            text(out, name, SIDE, y, c.c.fg, TextAlign::Left);
            let top = v[0].max(v[1]).max(1e-9);
            for (m, color) in [(0, c.c.accent), (1, c.z)] {
                let at = y + 20.0 + 20.0 * m as f64;
                let letter = ["A", "B"][m];
                text(out, letter, SIDE, at, c.c.fg, TextAlign::Left);
                let room = (w - 2.0 * SIDE - 100.0).max(1.0);
                let len = room * v[m] / top;
                fill(out, SIDE + 18.0, at - 7.0, len, 14.0, color);
                let said = num(v[m], digits);
                text(out, said, SIDE + 24.0 + len, at, c.c.fg, TextAlign::Left);
            }
            y += 74.0;
        }
    }

    fn verdict(&self) -> Line {
        let bpb: [f64; 2] = std::array::from_fn(|i| bits(self.loss[i]) / self.bytes[i]);
        // 照畫面寫的位數比：寫出來一樣就算一樣
        let lower = |v: [f64; 2]| match (v[0] * 1000.0).round().total_cmp(&(v[1] * 1000.0).round())
        {
            std::cmp::Ordering::Less => Some("A"),
            std::cmp::Ordering::Greater => Some("B"),
            std::cmp::Ordering::Equal => None,
        };
        match (lower(self.loss), lower(bpb)) {
            (Some(l), Some(b)) if l != b => line(
                "注意",
                format!("{l} 的 loss 低，但 {b} 的 bpb 低（比較好）"),
                Tone::Bad,
            ),
            (_, Some(b)) => line("bpb 低的", b, Tone::Good),
            _ => line("bpb", "一樣", Tone::Plain),
        }
    }

    /// 第二段四個數：熵、交叉熵、兩個方向的 KL
    fn pq(&self) -> Vec<Line> {
        let infinite = |who: &str| format!("無限大：{who} 說不可能的事發生了");
        let h = entropy(&self.p);
        let ce = cross(&self.p, &self.q);
        let back = cross(&self.q, &self.p);
        let said = |v: Option<f64>, less: f64, who: &str| match v {
            Some(v) => (num((v - less).max(0.0), 3), Tone::Plain),
            None => (infinite(who), Tone::Bad),
        };
        let row = |name: &str, (v, tone): (String, Tone)| line(name, v, tone);
        vec![
            line("熵 H(P)", num(h, 3), Tone::Plain),
            row("交叉熵 H(P,Q)", said(ce, 0.0, "Q")),
            row("KL(P‖Q)", said(ce, h, "Q")),
            row("KL(Q‖P)", said(back, entropy(&self.q), "P")),
        ]
    }
}

impl Panel for Entropy {
    fn parts(&self) -> Vec<Part> {
        let slide = |key: &str, label: String, lo, hi, step, v: f64, text: String| Knob::Slide {
            key: key.into(),
            label,
            lo,
            hi,
            step,
            v,
            text,
        };
        let val = |key: &str, part: usize, name: &str| {
            let i = self.sel[part];
            let v = self.dist(part)[i];
            let label = format!("{name}「{}」的機率", WORDS[i]);
            slide(key, label, 0.0, 1.0, 0.01, v, percent(v))
        };
        let h = entropy(&self.h);
        let model = |m: usize, name: &str| {
            line(
                name,
                format!(
                    "困惑度 {}，bpb {}",
                    num(self.loss[m].exp(), 2),
                    num(bits(self.loss[m]) / self.bytes[m], 3)
                ),
                Tone::Plain,
            )
        };
        let nat = |key: &str, label: &str, m: usize| {
            let v = self.loss[m];
            slide(key, label.into(), 0.0, LOSS_HI, 0.05, v, num(v, 2))
        };
        let per = |key: &str, label: &str, m: usize| {
            let v = self.bytes[m];
            slide(key, label.into(), BYTES_LO, BYTES_HI, 0.1, v, num(v, 1))
        };
        vec![
            Part {
                knobs: vec![val("val", 0, "")],
                lines: vec![
                    line("熵（bits）", num(bits(h), 3), Tone::Good),
                    line("熵（nat）", num(h, 3), Tone::Plain),
                    line("最大（6 個一樣）", num((N as f64).log2(), 3), Tone::Plain),
                ],
            },
            Part {
                knobs: vec![
                    Knob::Pick {
                        key: "who".into(),
                        label: "調哪一組".into(),
                        options: vec!["P".into(), "Q".into()],
                        at: self.who,
                    },
                    val("val2", 1, ["P ", "Q "][self.who]),
                ],
                lines: self.pq(),
            },
            Part {
                knobs: vec![
                    nat("loss", "A 的 loss", 0),
                    per("bytes", "A 一個 token 幾個 byte", 0),
                    nat("loss2", "B 的 loss", 1),
                    per("bytes2", "B 一個 token 幾個 byte", 1),
                ],
                lines: vec![model(0, "A"), model(1, "B"), self.verdict()],
            },
        ]
    }

    fn height(&self, part: usize, _w: f64) -> f64 {
        match part {
            0 => BASE + 28.0,
            1 => BASE + 46.0,
            _ => 14.0 + 74.0 * 3.0,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => self.draw_one(w, c, &mut out),
            1 => self.draw_two(w, c, &mut out),
            2 => self.draw_models(w, c, &mut out),
            _ => {}
        }
        out
    }

    fn tap(&mut self, part: usize, w: f64, x: f64, _y: f64) {
        if let Some(i) = column(w, x).filter(|_| part < 2) {
            self.sel[part] = i;
        }
    }

    fn down(&mut self, part: usize, w: f64, x: f64, y: f64) -> bool {
        self.grab = column(w, x)
            .filter(|&i| part < 2 && (y - (BASE - self.dist(part)[i] * TALL)).abs() <= GRAB);
        if let Some(i) = self.grab {
            self.sel[part] = i;
        }
        self.grab.is_some()
    }

    fn drag(&mut self, part: usize, _w: f64, _x: f64, y: f64) {
        if self.grab.is_some() {
            self.put(part, (BASE - y) / TALL);
        }
    }

    fn up(&mut self) {
        self.grab = None;
    }

    fn set(&mut self, key: &str, v: f64) {
        let tenth = |v: f64| (v * 10.0).round() / 10.0;
        let cent = |v: f64| (v * 100.0).round() / 100.0;
        match key {
            "val" => self.put(0, v),
            "val2" => self.put(1, v),
            "who" => self.who = usize::from(v >= 0.5),
            "loss" => self.loss[0] = cent(v).clamp(0.0, LOSS_HI),
            "loss2" => self.loss[1] = cent(v).clamp(0.0, LOSS_HI),
            "bytes" => self.bytes[0] = tenth(v).clamp(BYTES_LO, BYTES_HI),
            "bytes2" => self.bytes[1] = tenth(v).clamp(BYTES_LO, BYTES_HI),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({
            "h": self.h, "p": self.p, "q": self.q, "who": self.who, "sel": self.sel,
            "loss": self.loss, "bytes": self.bytes,
        })
    }

    fn load(&mut self, v: &Value) {
        // 六個都不是負的、加起來是 1 才收
        let dist = |v: &Value| {
            let a: Vec<f64> = v.as_array()?.iter().filter_map(Value::as_f64).collect();
            let a = Dist::try_from(a).ok()?;
            let ok = a.iter().all(|&x| x >= 0.0) && (a.iter().sum::<f64>() - 1.0).abs() < 1e-6;
            ok.then_some(a)
        };
        for (key, to) in [("h", &mut self.h), ("p", &mut self.p), ("q", &mut self.q)] {
            if let Some(d) = dist(&v[key]) {
                *to = d;
            }
        }
        if let Some(who) = v["who"].as_u64() {
            self.who = usize::from(who > 0);
        }
        for i in 0..2 {
            if let Some(s) = v["sel"][i].as_u64().filter(|&s| s < N as u64) {
                self.sel[i] = s as usize;
            }
        }
        for (i, (loss, bytes)) in [("loss", "bytes"), ("loss2", "bytes2")]
            .into_iter()
            .enumerate()
        {
            if let Some(x) = v["loss"][i].as_f64() {
                self.set(loss, x);
            }
            if let Some(x) = v["bytes"][i].as_f64() {
                self.set(bytes, x);
            }
        }
    }

    fn seen(&self) -> Vec<String> {
        let list = |d: &Dist| {
            (0..N)
                .map(|i| format!("{} {}", WORDS[i], percent(d[i])))
                .collect::<Vec<_>>()
                .join("、")
        };
        let pq: Vec<String> = self
            .pq()
            .into_iter()
            .map(|l| format!("{} {}", l.label, l.value))
            .collect();
        let model = |m: usize| {
            format!(
                "loss {}、每 token {} byte → 困惑度 {}、bpb {}",
                num(self.loss[m], 2),
                num(self.bytes[m], 1),
                num(self.loss[m].exp(), 2),
                num(bits(self.loss[m]) / self.bytes[m], 3)
            )
        };
        vec![
            format!(
                "機率：{}；熵 {} bits",
                list(&self.h),
                num(bits(entropy(&self.h)), 3)
            ),
            format!(
                "P：{}；Q：{}；{}",
                list(&self.p),
                list(&self.q),
                pq.join("、")
            ),
            format!("A：{}；B：{}", model(0), model(1)),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::clean;
    use super::*;

    #[test]
    fn equal_bpb_is_called_equal() {
        let mut m = Math::new("entropy", &Value::Null).unwrap();
        for (key, v) in [
            ("loss", 0.05),
            ("bytes", 1.0),
            ("loss2", 0.25),
            ("bytes2", 5.0),
        ] {
            m.set(key, v);
        }
        assert_eq!(m.parts()[2].lines[2].value, "一樣");
    }

    fn new() -> Math {
        Math::new("entropy", &Value::Null).unwrap()
    }

    #[test]
    fn lesson_numbers() {
        let mut m = new();
        assert_eq!(m.parts()[0].lines[0].value, "1.5");
        assert_eq!(m.parts()[1].lines[2].value, "0.511");
        assert_eq!(m.parts()[2].lines[0].value, "困惑度 7.39，bpb 0.962");
        assert_eq!(m.parts()[2].lines[1].value, "困惑度 4.48，bpb 1.082");
        assert_eq!(m.parts()[2].lines[2].tone, Tone::Bad);
        m.set("loss2", 2.0);
        m.set("bytes2", 3.0);
        assert_eq!(m.parts()[2].lines[2].value, "一樣");
    }

    #[test]
    fn one_bar_is_zero_and_q_zero_is_infinite_in_words() {
        let mut m = new();
        m.set("val", 1.0);
        assert_eq!(m.parts()[0].lines[0].value, "0");
        // 全部收回 0：其他五根平分
        m.set("val", 0.0);
        assert_eq!(m.parts()[0].lines[0].value, num(5f64.log2(), 3));
        let w = 330.0;
        m.tap(1, w, middle(w, 1), 0.0);
        m.set("val2", 0.0);
        assert_eq!(m.parts()[1].lines[2].value, "無限大：Q 說不可能的事發生了");
        clean(&m, 3);
    }

    #[test]
    fn drag_keeps_the_sum_and_state_returns() {
        let mut m = new();
        let w = 330.0;
        assert!(!m.down(0, w, middle(w, 0), 20.0));
        assert!(m.down(0, w, middle(w, 3), BASE - 4.0));
        m.drag(0, w, 0.0, BASE - TALL * 0.4);
        m.up();
        let h: Vec<f64> = serde_json::from_value(m.save()["h"].clone()).unwrap();
        assert!((h.iter().sum::<f64>() - 1.0).abs() < 1e-9 && (h[3] - 0.4).abs() < 1e-9);
        m.set("loss", 0.0);
        m.set("bytes", 6.0);
        let mut n = new();
        n.load(&m.save());
        assert_eq!(n.save(), m.save());
    }
}
