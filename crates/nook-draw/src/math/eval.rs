//! 評估課短例。教材給每個設定的讀數，圖依原位置排格，長文實測另列。
use super::inference::{index, pick, press, slide};
use super::*;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Eval {
    task: Task,
    guess: Option<usize>,
    shown: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Task {
    Split {
        docs: usize,
        len: usize,
        window: usize,
        stride: usize,
        overlap: [usize; 2],
        mode: usize,
    },
    Mask {
        loss: [f64; 2],
        equal: f64,
        weighted: Vec<Vec<f64>>,
        lengths: [usize; 2],
    },
    Stride {
        tokens: usize,
        context: usize,
        strides: Vec<u32>,
        measured: Vec<Line>,
        stride: usize,
        win: usize,
    },
}

fn count(v: &Value, lo: usize, hi: usize) -> Option<usize> {
    let n = usize::try_from(v.as_u64()?).ok()?;
    (lo..=hi).contains(&n).then_some(n)
}

fn loss(v: &Value) -> Option<f64> {
    v.as_f64().filter(|x| x.is_finite() && *x >= 0.0)
}

fn measurements(v: &Value) -> Vec<Line> {
    let mut lines = vec![];
    // 同一組實測固定模型、上下文和目標，避免把不同實驗混成步幅比較。
    let first = &v[0];
    for row in v.as_array().into_iter().flatten().take(8) {
        if ["model", "context", "targets"]
            .iter()
            .any(|k| row[*k] != first[*k])
        {
            continue;
        }
        let (Some(ctx), Some(step)) = (row["context"].as_u64(), row["stride"].as_u64()) else {
            continue;
        };
        if step == 0 || step > ctx {
            continue;
        }
        if lines.is_empty() {
            let model: String = row["model"]
                .as_str()
                .unwrap_or("未註明")
                .chars()
                .take(16)
                .collect();
            let n = row["targets"]
                .as_u64()
                .map_or_else(|| "未量".to_string(), commas);
            lines.push(line(
                "長文實測",
                format!("{model} · 上下文 {}", commas(ctx)),
                Tone::Plain,
            ));
            lines.push(line("計分目標", n, Tone::Plain));
            lines.push(line("步幅", "平均 NLL / 毫秒", Tone::Plain));
        }
        let reading =
            |key: &str, d| loss(&row[key]).map_or_else(|| "未量".to_string(), |x| num(x, d));
        lines.push(line(
            &commas(step),
            format!("{} / {}", reading("nll", 5), reading("ms", 2)),
            Tone::Plain,
        ));
    }
    if lines.is_empty() {
        lines.push(line("長文實測", "未量", Tone::Plain));
    }
    lines
}

impl Eval {
    pub(super) fn new(kind: &str, p: &Value) -> Option<Self> {
        let task = match kind {
            "splitdoc" => {
                let docs = count(&p["docs"], 2, 4)?;
                let len = count(&p["length"], 4, 16)?;
                let window = count(&p["window"], 1, len - 1)?;
                let stride = count(&p["stride"], 1, window.min(len - window))?;
                let overlap = [
                    count(&p["overlap"][0], 0, docs * len)?,
                    count(&p["overlap"][1], 0, 0)?,
                ];
                Task::Split {
                    docs,
                    len,
                    window,
                    stride,
                    overlap,
                    mode: 0,
                }
            }
            "maskmean" => {
                let max = count(&p["max"], 2, 16)?;
                let lengths = [
                    count(&p["lengths"][0], 1, max)?,
                    count(&p["lengths"][1], 1, max)?,
                ];
                let weighted = (0..max)
                    .map(|a| (0..max).map(|b| loss(&p["weighted"][a][b])).collect())
                    .collect::<Option<_>>()?;
                Task::Mask {
                    loss: [loss(&p["loss"][0])?, loss(&p["loss"][1])?],
                    equal: loss(&p["equal"])?,
                    weighted,
                    lengths,
                }
            }
            "strideeval" => {
                let tokens = count(&p["tokens"], 4, 24)?;
                let context = count(&p["context"], 2, tokens - 1)?;
                let steps = p["strides"].as_array()?;
                if !(2..=4).contains(&steps.len()) {
                    return None;
                }
                let mut strides = vec![];
                for s in steps {
                    let step = count(s, 1, context)? as u32;
                    if strides.contains(&step) {
                        return None;
                    }
                    strides.push(step);
                }
                Task::Stride {
                    tokens,
                    context,
                    strides,
                    measured: measurements(&p["measured"]),
                    stride: 0,
                    win: 0,
                }
            }
            _ => return None,
        };
        Some(Self {
            task,
            guess: None,
            shown: false,
        })
    }

    fn question(&self) -> (&'static str, [&'static str; 3]) {
        match self.task {
            Task::Split { .. } => ("哪種重疊較少？", ["先切窗", "按文件", "一樣"]),
            Task::Mask { .. } => ("加權比等權？", ["低", "相同", "高"]),
            Task::Stride { .. } => ("步幅加大，總計分位置？", ["變少", "不變", "變多"]),
        }
    }

    fn lines(&self) -> Vec<Line> {
        if !self.shown {
            return vec![line(
                "先猜",
                self.guess.map_or("選一個答案", |i| self.question().1[i]),
                Tone::Plain,
            )];
        }
        let mut lines = vec![];
        let answer = match &self.task {
            Task::Split { overlap, mode, .. } => {
                lines.push(line(
                    "跨集合重疊",
                    format!("{} 個原位置", overlap[*mode]),
                    Tone::Plain,
                ));
                lines.push(line(
                    "先切窗 / 按文件",
                    format!("{} / {}", overlap[0], overlap[1]),
                    Tone::Plain,
                ));
                if overlap[0] == overlap[1] {
                    2
                } else {
                    1
                }
            }
            Task::Mask {
                equal,
                weighted,
                lengths: [a, b],
                ..
            } => {
                let value = weighted[a - 1][b - 1];
                lines.push(line("兩段等權", num(*equal, 4), Tone::Plain));
                lines.push(line("有效位置加權", num(value, 4), Tone::Plain));
                if value < *equal {
                    0
                } else if value > *equal {
                    2
                } else {
                    1
                }
            }
            Task::Stride {
                tokens,
                context,
                strides,
                stride,
                win,
                measured,
            } => {
                let window = Window::at(*tokens, *context, strides[*stride] as usize, *win);
                lines.push(line(
                    "本窗新目標",
                    format!("{} 個", window.end - window.previous),
                    Tone::Plain,
                ));
                lines.push(line(
                    "已計 / 全文",
                    format!("{} / {}", window.end, tokens - 1),
                    Tone::Plain,
                ));
                lines.extend_from_slice(measured);
                1
            }
        };
        lines.insert(
            0,
            line(
                self.question().0,
                self.question().1[answer],
                if self.guess == Some(answer) {
                    Tone::Good
                } else {
                    Tone::Bad
                },
            ),
        );
        lines
    }
}

// 輸入 [start,end) 預測 (start,end]，前窗已計到 previous（含）。
struct Window {
    start: usize,
    previous: usize,
    end: usize,
}

fn last(tokens: usize, context: usize, step: usize) -> usize {
    (tokens - 1 - context).div_ceil(step)
}

impl Window {
    fn at(tokens: usize, context: usize, step: usize, win: usize) -> Self {
        let start = win * step;
        Self {
            start,
            previous: if win == 0 { 0 } else { start + context - step },
            end: (start + context).min(tokens - 1),
        }
    }
}

fn choices(key: &str, label: &str, options: &[&str], at: usize) -> Knob {
    Knob::Pick {
        key: key.into(),
        label: label.into(),
        options: options.iter().map(|s| s.to_string()).collect(),
        at,
    }
}

impl Panel for Eval {
    fn parts(&self) -> Vec<Part> {
        let mut knobs = vec![];
        match &self.task {
            Task::Split { mode, .. } => {
                knobs.push(choices("mode", "分配方式", &["先切窗", "按文件"], *mode))
            }
            Task::Mask {
                weighted, lengths, ..
            } => {
                knobs.push(slide("a", "A 有效長度", 1, weighted.len(), lengths[0]));
                knobs.push(slide("b", "B 有效長度", 1, weighted.len(), lengths[1]));
            }
            Task::Stride {
                strides, stride, ..
            } => {
                knobs.push(pick("stride", "步幅", strides, *stride));
                if self.shown {
                    knobs.extend([press("prev", "上一窗"), press("next", "下一窗")]);
                }
            }
        }
        if !self.shown {
            let (label, options) = self.question();
            knobs.push(choices(
                "guess",
                label,
                &options,
                self.guess.unwrap_or(options.len()),
            ));
            if self.guess.is_some() {
                knobs.push(press("show", "看結果"));
            }
        }
        vec![Part {
            knobs,
            lines: self.lines(),
        }]
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "guess" if !self.shown => self.guess = Some(index(v, 2)),
            "show" if self.guess.is_some() => self.shown = true,
            _ => match &mut self.task {
                Task::Split { mode, .. } if key == "mode" => *mode = index(v, 1),
                Task::Mask {
                    lengths, weighted, ..
                } if matches!(key, "a" | "b") => {
                    lengths[usize::from(key == "b")] = index(v, weighted.len()).max(1)
                }
                Task::Stride {
                    tokens,
                    context,
                    strides,
                    stride,
                    win,
                    ..
                } => {
                    if key == "stride" {
                        *stride = index(v, strides.len() - 1);
                    }
                    let max = last(*tokens, *context, strides[*stride] as usize);
                    *win = match key {
                        "prev" => win.saturating_sub(1),
                        "next" => (*win + 1).min(max),
                        "win" => index(v, max),
                        _ => (*win).min(max),
                    };
                }
                _ => {}
            },
        }
    }

    fn save(&self) -> Value {
        let mut v = match self.task {
            Task::Split { mode, .. } => json!({"mode":mode}),
            Task::Mask {
                lengths: [a, b], ..
            } => json!({"a":a,"b":b}),
            Task::Stride { stride, win, .. } => json!({"stride":stride,"win":win}),
        };
        v["guess"] = json!(self.guess);
        v["shown"] = json!(self.shown);
        v
    }

    fn load(&mut self, v: &Value) {
        self.guess = count(&v["guess"], 0, 2);
        self.shown = self.guess.is_some() && v["shown"] == true;
        for key in ["mode", "a", "b", "stride", "win"] {
            if let Some(n) = v[key].as_u64() {
                self.set(key, n as f64);
            }
        }
    }

    fn seen(&self) -> Vec<String> {
        self.lines()
            .iter()
            .map(|l| format!("{} {}", l.label, l.value))
            .collect()
    }
    fn height(&self, _: usize, _: f64) -> f64 {
        match self.task {
            Task::Split { docs, .. } => 66. + docs as f64 * 70.,
            Task::Mask { .. } => 186.,
            Task::Stride { .. } => 166.,
        }
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let fg = c.c.fg;
        let accent = c.c.accent;
        let left = TextAlign::Left;
        match &self.task {
            Task::Split {
                docs,
                len,
                window,
                stride,
                mode,
                ..
            } => {
                text(
                    &mut out,
                    format!("每篇 {len} 格　窗長 {window}　步幅 {stride}"),
                    10.,
                    16.,
                    fg,
                    left,
                );
                for doc in 0..*docs {
                    let y = 48. + doc as f64 * 70.;
                    let mut sets = [0u8; 16];
                    for (i, start) in (0..=len - window).step_by(*stride).enumerate() {
                        let group = if *mode == 0 { i % 2 } else { doc % 2 };
                        for cell in &mut sets[start..start + window] {
                            *cell |= 1 << group;
                        }
                    }
                    for row in 0..2 {
                        let label = if row == 0 { "訓練" } else { "驗證" };
                        let y = y + row as f64 * 25.;
                        text(&mut out, format!("{} {label}", doc + 1), 10., y, fg, left);
                        for (i, &set) in sets[..*len].iter().enumerate() {
                            let color = if !self.shown || set & (1 << row) == 0 {
                                None
                            } else if set == 3 {
                                Some(c.x)
                            } else {
                                Some(accent)
                            };
                            cell(&mut out, w, c, *len, i, y, color);
                            if self.shown && set == 3 {
                                let x = middle(w, *len, i);
                                text(&mut out, "×", x, y, fg, TextAlign::Center);
                            }
                        }
                    }
                }
                let note = if !self.shown {
                    "先猜哪種分法較少重疊"
                } else if *mode == 0 {
                    "按窗交替分配　× 同一位置兩邊都用"
                } else {
                    "整篇分配　每篇只進一個集合"
                };
                text(&mut out, note, 10., self.height(0, w) - 16., fg, left);
            }
            Task::Mask {
                loss,
                equal,
                weighted,
                lengths: [a, b],
            } => {
                text(&mut out, "實色是有效位置，空格不計", 10., 16., fg, left);
                for (row, n) in [*a, *b].into_iter().enumerate() {
                    let y = 48. + row as f64 * 32.;
                    let label = if row == 0 { "A" } else { "B" };
                    text(&mut out, format!("{label} × {n}"), 10., y, fg, left);
                    for i in 0..weighted.len() {
                        cell(
                            &mut out,
                            w,
                            c,
                            weighted.len(),
                            i,
                            y,
                            (i < n).then_some(accent),
                        );
                    }
                }
                text(
                    &mut out,
                    format!("每格損失　A {}　B {}", num(loss[0], 3), num(loss[1], 3)),
                    10.,
                    108.,
                    fg,
                    left,
                );
                if self.shown {
                    let max = loss[0].max(loss[1]).max(f64::EPSILON);
                    // 兩條用相同的刻度，數字位數不能改變長度。
                    let values = [*equal, weighted[a - 1][b - 1]];
                    let room = m
                        .measure("0.0000", &make_font(FONT, "sans-serif", None))
                        .width;
                    for (i, label) in ["兩段等權", "位置加權"].iter().enumerate() {
                        let y = 137. + i as f64 * 28.;
                        let width = (w - 96. - room).max(0.) * (values[i] / max).min(1.);
                        text(&mut out, *label, 10., y, fg, left);
                        if width > 0. {
                            fill(&mut out, 80., y - 6., width, 12., [c.c.muted, accent][i]);
                        }
                        text(&mut out, num(values[i], 4), 86. + width, y, fg, left);
                    }
                } else {
                    text(&mut out, "哪一段會更影響加權平均？", 10., 148., fg, left);
                }
            }
            Task::Stride {
                tokens,
                context,
                strides,
                stride,
                win,
                ..
            } => {
                let step = strides[*stride] as usize;
                let n = *tokens;
                let t = Window::at(n, *context, step, *win);
                let pitch = (w - 68.) / n as f64;
                let ticks = (20. / pitch.max(1.)).ceil() as usize;
                text(
                    &mut out,
                    format!("{n} 個 token　上下文 {context}　步幅 {step}"),
                    10.,
                    16.,
                    fg,
                    left,
                );
                for (row, label) in ["上下文", "新目標"].iter().enumerate() {
                    let y = 75. + row as f64 * 32.;
                    text(&mut out, *label, 10., y, fg, left);
                    for i in 0..n {
                        let on = if row == 0 {
                            (t.start..t.end).contains(&i)
                        } else {
                            i > t.previous && i <= t.end
                        };
                        let color = if row == 0 { c.c.muted } else { accent };
                        cell(&mut out, w, c, n, i, y, (self.shown && on).then_some(color));
                        if row == 0
                            && (i == n - 1 || (i.is_multiple_of(ticks) && n - 1 - i >= ticks))
                        {
                            text(
                                &mut out,
                                i.to_string(),
                                middle(w, n, i),
                                45.,
                                fg,
                                TextAlign::Center,
                            );
                        }
                    }
                }
                let note = if self.shown {
                    let first = t.previous + 1;
                    let range = if first == t.end {
                        first.to_string()
                    } else {
                        format!("{first}–{}", t.end)
                    };
                    format!(
                        "第 {} / {} 窗　只計位置 {range}",
                        win + 1,
                        last(n, *context, step) + 1
                    )
                } else {
                    "先猜步幅對計分位置總數的影響".into()
                };
                text(&mut out, note, 10., 143., fg, left);
            }
        }
        out
    }
}

fn middle(w: f64, n: usize, i: usize) -> f64 {
    58. + (w - 68.) / n as f64 * (i as f64 + 0.5)
}

fn cell(
    out: &mut Vec<Prim>,
    w: f64,
    c: &WaveColors,
    n: usize,
    i: usize,
    y: f64,
    color: Option<u32>,
) {
    let dx = (w - 68.) / n as f64;
    let x = 58. + dx * i as f64;
    let width = (dx - 2.).max(1.);
    if let Some(color) = color {
        fill(out, x + 1., y - 9., width, 18., mix(c.c.bg, color, 0.45));
        frame(out, x + 1., y - 9., width, 18., color);
    } else {
        frame(out, x + 1., y - 9., width, 18., c.c.line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    fn picture(m: &Math, w: f64) -> Vec<Prim> {
        m.prims(0, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer)
    }

    fn check(kind: &str, p: &Value, guess: usize) -> Math {
        let mut m = Math::new(kind, p).unwrap();
        m.set("show", 0.);
        assert_eq!(m.save()["shown"], false);
        m.set("guess", guess as f64);
        assert_eq!(m.seen().len(), 1);
        assert!(m.table().is_none());
        for w in [330., 800.] {
            let pic = picture(&m, w);
            // 先猜時只能填兩段的有效位置，不能畫出答案條、交集或計分格。
            let filled = pic
                .iter()
                .filter(|p| matches!(p, Prim::Rect { .. }))
                .count();
            assert_eq!(filled, if kind == "maskmean" { 8 } else { 0 });
            assert!(!pic.iter().any(|p|matches!(p, Prim::Text{text,..} if text=="×" || text=="2.5" || text.contains("只計位置"))));
        }
        super::super::tests::clean(&m, 1);
        m.set("show", 0.);
        assert_eq!(m.parts()[0].lines[0].tone, Tone::Good);
        super::super::tests::clean(&m, 1);
        let mut copy = Math::new(kind, p).unwrap();
        copy.load(&m.save());
        assert_eq!(copy, m);
        m
    }

    #[test]
    fn split_and_mask() {
        let p = json!({"docs":2,"length":10,"window":4,"stride":2,"overlap":[12,0]});
        let mut m = check("splitdoc", &p, 1);
        for (mode, n) in [(0, 12), (1, 0)] {
            m.set("mode", mode as f64);
            assert_eq!(m.parts()[0].lines[1].value, format!("{n} 個原位置"));
            // 每個交集在訓練、驗證兩列各標一次。
            assert_eq!(
                picture(&m, 330.)
                    .iter()
                    .filter(|x| matches!(x,Prim::Text{text,..} if text=="×"))
                    .count(),
                2 * n
            );
        }
        let weights: Vec<Vec<f64>> = (1..=8)
            .map(|a| {
                (1..=8)
                    .map(|b| (a + 3 * b) as f64 / (a + b) as f64)
                    .collect()
            })
            .collect();
        let p = json!({"loss":[1,3],"lengths":[2,6],"max":8,"equal":2,"weighted":weights});
        let mut m = check("maskmean", &p, 2);
        assert_eq!(m.parts()[0].lines[2].value, "2.5");
        m.set("a", 6.);
        assert_eq!(m.parts()[0].lines[2].value, "2");
        m.set("b", 2.);
        assert_eq!(m.parts()[0].lines[2].value, "1.5");
        assert_eq!(m.parts()[0].lines[1].value, "2");
    }

    #[test]
    fn stride_once() {
        for (n, step, windows) in [(13, 1, 9), (13, 2, 5), (13, 4, 3), (12, 3, 4)] {
            assert_eq!(last(n, 4, step) + 1, windows);
            let mut scored = vec![];
            for i in 0..windows {
                let t = Window::at(n, 4, step, i);
                assert_eq!(t.start, i * step);
                assert!(t.end - t.start <= 4 && t.previous >= t.start);
                scored.extend(t.previous + 1..=t.end);
            }
            assert_eq!(scored, (1..n).collect::<Vec<_>>());
        }
        let mut p = json!({"tokens":13,"context":4,"strides":[1,2,4]});
        let mut m = check("strideeval", &p, 1);
        assert!(m.seen().contains(&"長文實測 未量".into()));
        m.set("win", 8.);
        m.set("stride", 2.);
        m.set("next", 0.);
        assert_eq!(m.save()["win"], 2);
        m.set("prev", 0.);
        assert_eq!(m.parts()[0].lines[2].value, "8 / 12");
        p["measured"] = json!([{"model":"a","context":64,"stride":2,"nll":1.23456,"ms":null,"targets":20000},{"model":"b","context":64,"stride":2,"nll":9.99,"ms":0,"targets":20000}]);
        let mut m = Math::new("strideeval", &p).unwrap();
        m.load(&json!({"shown":true,"guess":4,"stride":99,"win":99}));
        assert_eq!(m.save()["shown"], false);
        assert!(!format!("{:?}", m.parts()).contains("1.2345"));
        m.set("guess", 1.);
        m.set("show", 0.);
        assert!(m.seen().join(" ").contains("1.23456 / 未量"));
        assert!(!m.seen().join(" ").contains("9.99"));
        super::super::tests::clean(&m, 1);
        p["strides"] = json!([0, 2]);
        assert!(Math::new("strideeval", &p).is_none());
    }
}
