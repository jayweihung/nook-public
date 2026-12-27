//! 一次訓練到底做了什麼（loop-1）：文字切成 token、框出長度 T 的窗和右移一格的答案；
//! 一批幾個 token、一輪幾步；一步的五格，和沒清掉上一步梯度會怎樣。
use super::*;

/// 一個字一個 token
const TEXT: &str = "床前明月光，疑是地上霜。舉頭望明月，低頭思故鄉。白日依山盡，黃河入海流。欲窮千里目，更上一層樓。春眠不覺曉，處處聞啼鳥。夜來風雨聲，花落知多少。紅豆生南國，春來發幾枝。願君多采擷，此物最相思。";
/// 第二段算步數用的訓練資料：Tiny Shakespeare 切 90% 的字元數
const DATA: usize = 1_003_854;
const T_LO: usize = 2;
const T_HI: usize = 64;
const B_HI: usize = 128;
/// 第一段最多畫幾個位置
const SHOWN: usize = 14;
const CELL_H: f64 = 44.0;
const ROW_H: f64 = 26.0;
/// 一排位置：上面位置號、看的字、要猜的字
const BLOCK_H: f64 = 16.0 + CELL_H * 2.0 + 8.0;
const BOX_H: f64 = 44.0;
const BOX_GAP: f64 = 6.0;
const BARS: usize = 8;
const BAR_H: f64 = 18.0;
/// 三步各自算出來的梯度（示意）
const GRADS: [f64; 3] = [1.0, 0.8, 1.2];
/// 名字、讀什麼、改什麼
const STAGES: [(&str, &str, &str); 5] = [
    ("取一批", "資料和抽到的起點", "x 和 y，各 B×T 個 token"),
    ("前向", "x 和現在的參數", "logits：B×T 列，每列一個詞表長"),
    ("loss", "logits 和 y", "一個數：這批猜得多差"),
    (
        "反向",
        "loss 和前向留下的中間值",
        "每個參數的梯度（加在原本的值上）",
    ),
    ("更新", "梯度", "參數"),
];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Batch {
    at: usize,
    t: usize,
    b: usize,
    stride: usize,
    /// 第一段點到的位置（從 0）
    pos: usize,
    stage: usize,
    zero: bool,
    /// 動過窗或位置了沒：課文先問「一個窗幾題」，沒動手不寫答案
    moved: bool,
}

fn chars() -> Vec<char> {
    TEXT.chars().collect()
}

fn per_row(w: f64) -> usize {
    ((w / 24.0) as usize).max(1)
}

/// 第一段一排幾格、每格多寬：每格至少 44，各排平均分（8 格在窄畫面是 4＋4，不留一格落單）
fn grid(w: f64, shown: usize) -> (usize, f64) {
    let fit = ((w / CELL_H) as usize).clamp(1, shown);
    let cols = shown.div_ceil(shown.div_ceil(fit));
    (cols, (w / cols as f64).min(56.0))
}

impl Batch {
    pub(super) fn new() -> Batch {
        Batch {
            at: 0,
            t: 8,
            b: 4,
            stride: 8,
            pos: 3,
            stage: 0,
            zero: true,
            moved: false,
        }
    }

    fn last_at(&self) -> usize {
        chars().len() - self.t - 1
    }

    fn shown(&self) -> usize {
        self.t.min(SHOWN)
    }

    fn windows(&self) -> usize {
        (DATA - self.t - 1) / self.stride + 1
    }

    /// 湊不滿一批的丟掉
    fn steps(&self) -> usize {
        self.windows() / self.b
    }

    /// 位置 `pos` 看得到的字和要猜的字
    fn guess(&self) -> (String, char) {
        let s = chars();
        let end = self.at + self.pos + 1;
        let seen: String = s[self.at..end].iter().collect();
        let n = seen.chars().count();
        let seen = if n > 10 {
            format!("…{}", seen.chars().skip(n - 10).collect::<String>())
        } else {
            seen
        };
        (seen, s[end])
    }

    fn grad(&self, step: usize) -> f64 {
        if self.zero {
            GRADS[step]
        } else {
            GRADS[..=step].iter().sum()
        }
    }

    fn text_h(w: f64) -> f64 {
        chars().len().div_ceil(per_row(w)) as f64 * ROW_H + 10.0
    }

    fn draw_window(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let s = chars();
        let n = per_row(w);
        let cw = w / n as f64;
        for (i, ch) in s.iter().enumerate() {
            let (x, y) = ((i % n) as f64 * cw, (i / n) as f64 * ROW_H);
            let inside = (self.at..self.at + self.t).contains(&i);
            if inside {
                fill(
                    out,
                    x,
                    y + 1.0,
                    cw,
                    ROW_H - 2.0,
                    mix(c.c.bg, c.c.accent, 0.3),
                );
            }
            // 答案的窗右移一格：底下畫一條線
            if (self.at + 1..=self.at + self.t).contains(&i) {
                fill(out, x + 2.0, y + ROW_H - 4.0, cw - 4.0, 2.0, c.z);
            }
            let tone = if inside { c.c.fg } else { c.c.muted };
            text(
                out,
                ch.to_string(),
                x + cw / 2.0,
                y + ROW_H / 2.0,
                tone,
                TextAlign::Center,
            );
        }
        let top = Batch::text_h(w);
        let (cols, cw) = grid(w, self.shown());
        for i in 0..self.shown() {
            let x = (i % cols) as f64 * cw;
            let y = top + (i / cols) as f64 * BLOCK_H;
            let on = i == self.pos;
            let mid = x + cw / 2.0;
            text(
                out,
                (i + 1).to_string(),
                mid,
                y + 8.0,
                c.c.muted,
                TextAlign::Center,
            );
            for (row, (ch, tone)) in [(s[self.at + i], c.c.accent), (s[self.at + i + 1], c.z)]
                .into_iter()
                .enumerate()
            {
                let cy = y + 16.0 + row as f64 * CELL_H;
                // 位置 i 看得到前面全部：x 列到它為止塗色
                if on && row == 1 || row == 0 && i <= self.pos {
                    fill(
                        out,
                        x + 2.0,
                        cy + 2.0,
                        cw - 4.0,
                        CELL_H - 4.0,
                        mix(c.c.bg, tone, 0.3),
                    );
                }
                frame_w(
                    out,
                    x + 2.0,
                    cy + 2.0,
                    cw - 4.0,
                    CELL_H - 4.0,
                    tone,
                    if on { 2.5 } else { 1.0 },
                );
                text(
                    out,
                    ch.to_string(),
                    mid,
                    cy + CELL_H / 2.0,
                    c.c.fg,
                    TextAlign::Center,
                );
            }
        }
    }

    fn draw_bars(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let n = self.b.min(BARS);
        // 最後一窗的右緣貼齊畫面
        let span = (self.stride * (n - 1) + self.t + 1) as f64;
        let k = w / span;
        for i in 0..n {
            let x = (self.stride * i) as f64 * k;
            let y = i as f64 * BAR_H;
            fill(out, x, y + 3.0, self.t as f64 * k, BAR_H - 6.0, c.c.accent);
            fill(out, x + self.t as f64 * k, y + 3.0, k, BAR_H - 6.0, c.z);
        }
        let y = n as f64 * BAR_H + 10.0;
        let said = if self.b > BARS {
            format!("這批 {} 窗，畫前 {BARS} 窗", self.b)
        } else {
            format!("這批的 {} 窗", self.b)
        };
        text(out, said, 0.0, y, c.c.fg, TextAlign::Left);
        let order = "長條＝x，尾端換色＝多出的答案；起點會打散";
        text(out, order, 0.0, y + 18.0, c.c.muted, TextAlign::Left);
    }

    fn draw_stages(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        for (i, (name, _, _)) in STAGES.iter().enumerate() {
            let y = i as f64 * (BOX_H + BOX_GAP);
            let on = i == self.stage;
            if on {
                fill(out, 0.0, y, w, BOX_H, mix(c.c.bg, c.c.accent, 0.3));
            }
            let tone = if on { c.c.accent } else { c.c.line };
            frame_w(
                out,
                1.0,
                y + 1.0,
                w - 2.0,
                BOX_H - 2.0,
                tone,
                if on { 2.5 } else { 1.0 },
            );
            text(
                out,
                format!("{}. {name}", i + 1),
                w / 2.0,
                y + BOX_H / 2.0,
                c.c.fg,
                TextAlign::Center,
            );
        }
        let top = 5.0 * (BOX_H + BOX_GAP) + 10.0;
        let head = if self.zero {
            "更新用的梯度：每步先清掉"
        } else {
            "更新用的梯度：沒清，一直加上去"
        };
        text(out, head, 0.0, top, c.c.fg, TextAlign::Left);
        let room = 100.0;
        let unit = (w - room - 40.0) / GRADS.iter().sum::<f64>();
        for i in 0..GRADS.len() {
            let y = top + 14.0 + i as f64 * 24.0;
            let v = self.grad(i);
            let tone = if self.zero || i == 0 { c.c.accent } else { c.x };
            text(
                out,
                format!("第 {} 步", i + 1),
                0.0,
                y + 9.0,
                c.c.muted,
                TextAlign::Left,
            );
            fill(out, room - 40.0, y + 2.0, v * unit, 14.0, tone);
            text(
                out,
                num(v, 1),
                room - 34.0 + v * unit,
                y + 9.0,
                c.c.fg,
                TextAlign::Left,
            );
        }
    }
}

impl Panel for Batch {
    fn parts(&self) -> Vec<Part> {
        // 位置類的滑桿從 0 數，寫出來的字跟旁邊、圖上一樣從 1 數
        let slide = |key: &str, label: &str, lo: usize, hi: usize, v: usize| Knob::Slide {
            key: key.into(),
            label: label.into(),
            lo: lo as f64,
            hi: hi as f64,
            step: 1.0,
            v: v as f64,
            text: (v + usize::from(key == "at" || key == "pos")).to_string(),
        };
        let (seen, next) = self.guess();
        let mut window = vec![line(
            &format!("第 {} 個位置", self.pos + 1),
            format!("看「{seen}」猜「{next}」"),
            Tone::Good,
        )];
        if self.moved {
            window.push(line(
                "一個窗出幾題",
                format!("{} 題（每個位置一題）", self.t),
                Tone::Plain,
            ));
        }
        if self.t > SHOWN {
            window.push(line("格子", format!("只畫前 {SHOWN} 個位置"), Tone::Plain));
        }
        let (name, reads, writes) = STAGES[self.stage];
        let mut step = vec![
            line("這一格", name, Tone::Plain),
            line("讀", reads, Tone::Plain),
            line("寫／改", writes, Tone::Good),
        ];
        step.push(if self.zero {
            line("梯度", "反向之前清掉：每步只用自己這批的", Tone::Good)
        } else {
            line(
                "梯度",
                "沒清：第 3 步拿三步的總和去更新，步子越跨越大",
                Tone::Bad,
            )
        });
        vec![
            Part {
                knobs: vec![
                    slide("at", "窗從第幾個字開始", 0, self.last_at(), self.at),
                    slide("t", "窗長 T", T_LO, T_HI, self.t),
                    slide("pos", "看第幾個位置", 0, self.shown() - 1, self.pos),
                ],
                lines: window,
            },
            Part {
                knobs: vec![
                    slide("b", "一批幾窗 B", 1, B_HI, self.b),
                    slide("t", "窗長 T", T_LO, T_HI, self.t),
                    slide("stride", "窗和窗隔幾個字", 1, T_HI, self.stride),
                ],
                lines: vec![
                    line(
                        "一步看幾個 token",
                        format!("{}×{}＝{}", self.b, self.t, commas(self.b * self.t)),
                        Tone::Good,
                    ),
                    line(
                        "資料切得出幾窗",
                        format!("{} 個 token → {} 窗", commas(DATA), commas(self.windows())),
                        Tone::Plain,
                    ),
                    line(
                        "走完一輪要幾步",
                        format!("{} 步（不滿一批的丟掉）", commas(self.steps())),
                        Tone::Good,
                    ),
                ],
            },
            Part {
                knobs: vec![
                    Knob::Pick {
                        key: "stage".into(),
                        label: "看哪一格".into(),
                        options: STAGES.iter().map(|s| s.0.to_string()).collect(),
                        at: self.stage,
                    },
                    Knob::Pick {
                        key: "zero".into(),
                        label: "上一步的梯度".into(),
                        options: vec!["有清".into(), "沒清".into()],
                        at: usize::from(!self.zero),
                    },
                ],
                lines: step,
            },
        ]
    }

    fn height(&self, part: usize, w: f64) -> f64 {
        match part {
            0 => Batch::text_h(w) + self.shown().div_ceil(grid(w, self.shown()).0) as f64 * BLOCK_H,
            1 => self.b.min(BARS) as f64 * BAR_H + 40.0,
            _ => 5.0 * (BOX_H + BOX_GAP) + 10.0 + 14.0 + 3.0 * 24.0,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => self.draw_window(w, c, &mut out),
            1 => self.draw_bars(w, c, &mut out),
            2 => self.draw_stages(w, c, &mut out),
            _ => {}
        }
        out
    }

    fn tap(&mut self, part: usize, w: f64, x: f64, y: f64) {
        if x < 0.0 || y < 0.0 {
            return;
        }
        match part {
            0 => {
                let (cols, cw) = grid(w, self.shown());
                let top = Batch::text_h(w);
                let col = (x / cw) as usize;
                if y >= top && col < cols {
                    let i = ((y - top) / BLOCK_H) as usize * cols + col;
                    if i < self.shown() {
                        self.set("pos", i as f64);
                    }
                } else if y < top - 10.0 {
                    // 點上面的字：窗從那裡開始
                    let n = per_row(w);
                    let i = (y / ROW_H) as usize * n + (x / (w / n as f64)) as usize;
                    self.set("at", i as f64);
                }
            }
            2 => {
                let i = (y / (BOX_H + BOX_GAP)) as usize;
                if i < STAGES.len() {
                    self.stage = i;
                }
            }
            _ => {}
        }
    }

    fn set(&mut self, key: &str, v: f64) {
        let v = v.round().max(0.0) as usize;
        self.moved |= matches!(key, "at" | "t" | "pos");
        match key {
            "at" => self.at = v.min(self.last_at()),
            "t" => {
                self.t = v.clamp(T_LO, T_HI);
                self.at = self.at.min(self.last_at());
                self.pos = self.pos.min(self.shown() - 1);
            }
            "b" => self.b = v.clamp(1, B_HI),
            "stride" => self.stride = v.clamp(1, T_HI),
            "pos" => self.pos = v.min(self.shown() - 1),
            "stage" => self.stage = v.min(STAGES.len() - 1),
            "zero" => self.zero = v == 0,
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({
            "at": self.at, "t": self.t, "b": self.b, "stride": self.stride,
            "pos": self.pos, "stage": self.stage, "zero": u8::from(!self.zero),
            "moved": self.moved,
        })
    }

    fn load(&mut self, v: &Value) {
        // t 先放，at 和 pos 才夾得對
        for key in ["t", "at", "b", "stride", "pos", "stage", "zero"] {
            if let Some(x) = v[key].as_f64() {
                self.set(key, x);
            }
        }
        // 放回狀態不算動手
        self.moved = v["moved"].as_bool().unwrap_or(false);
    }

    fn seen(&self) -> Vec<String> {
        let (seen, next) = self.guess();
        vec![
            format!(
                "窗從第 {} 個字開始、長 {}；第 {} 個位置看「{seen}」要猜「{next}」",
                self.at + 1,
                self.t,
                self.pos + 1
            ),
            format!(
                "B＝{}、T＝{}、窗隔 {}：一步 {} 個 token，一輪 {} 步",
                self.b,
                self.t,
                self.stride,
                commas(self.b * self.t),
                commas(self.steps())
            ),
            format!(
                "一步裡看的是「{}」；上一步的梯度{}",
                STAGES[self.stage].0,
                if self.zero { "有清" } else { "沒清" }
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::clean;
    use super::*;

    fn new() -> Math {
        Math::new("batch", &Value::Null).unwrap()
    }

    #[test]
    fn window_and_answer_are_one_apart() {
        let m = new();
        assert_eq!(m.parts()[0].lines[0].value, "看「床前明月」猜「光」");
        let p = m.parts();
        assert_eq!(p[1].lines[0].value, "4×8＝32");
        // (1003854 - 9) / 8 + 1 = 125481 窗
        assert_eq!(p[1].lines[2].value, "31,370 步（不滿一批的丟掉）");
    }

    #[test]
    fn slider_text_counts_like_the_lines() {
        let p = new().parts();
        let text = |i: usize| match &p[0].knobs[i] {
            Knob::Slide { text, .. } => text.clone(),
            _ => unreachable!(),
        };
        assert_eq!((text(0), text(2)), ("1".into(), "4".into()));
    }

    #[test]
    fn answer_shows_only_after_moving() {
        let mut m = new();
        let count = |m: &Math| m.parts()[0].lines.iter().any(|l| l.label == "一個窗出幾題");
        assert!(!count(&m));
        m.set("b", 8.0);
        assert!(!count(&m));
        m.set("pos", 1.0);
        assert!(count(&m));
    }

    #[test]
    fn no_lonely_cell_and_cells_stay_big() {
        assert_eq!(grid(330.0, 8).0, 4);
        assert_eq!(grid(400.0, 8).0, 8);
        for w in [330.0, 500.0, 800.0] {
            for shown in T_LO..=SHOWN {
                let (cols, cw) = grid(w, shown);
                assert!(
                    cw >= 44.0 && (shown % cols != 1 || cols == 1),
                    "{w} {shown} {cols}"
                );
            }
        }
    }

    #[test]
    fn taps_pick_a_position_and_a_stage() {
        let mut m = new();
        let w = 330.0;
        // 330 寬的 8 格是 4＋4：第二排第 2 格是位置 5
        m.tap(0, w, grid(w, 8).1 * 1.5, Batch::text_h(w) + BLOCK_H + 30.0);
        assert_eq!(m.save()["pos"], json!(5));
        m.tap(2, w, 10.0, 3.0 * (BOX_H + BOX_GAP) + 5.0);
        assert_eq!(m.save()["stage"], json!(3));
        m.tap(0, w, w / 13.0 * 2.5, 5.0);
        assert_eq!(m.save()["at"], json!(2));
    }

    #[test]
    fn forgetting_to_clear_piles_up() {
        let mut s = Batch::new();
        assert_eq!(s.grad(2), 1.2);
        s.set("zero", 1.0);
        assert_eq!(s.grad(2), 3.0);
    }

    #[test]
    fn extremes_stay_readable_and_state_returns() {
        let mut m = new();
        for (key, v) in [
            ("t", 64.0),
            ("at", 999.0),
            ("b", 128.0),
            ("stride", 64.0),
            ("pos", 99.0),
        ] {
            m.set(key, v);
        }
        clean(&m, 3);
        let mut n = new();
        n.load(&m.save());
        assert_eq!(n.save(), m.save());
        n.set("t", 2.0);
        clean(&n, 3);
    }
}
