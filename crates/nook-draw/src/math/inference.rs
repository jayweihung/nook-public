//! 第五批的推論圖。比較數字取課文 rows，KV 容量沿用模型設計台。
use super::*;
use nook_core::llm::{Config, Load, Machine, Roof as Limit, PRESETS};

const HIDDEN: &str = "先想一想，再動手比較";
const MISSING: &str = "這個設定沒有資料";
/// 還沒按之前讀數先佔位：按下去才長出來會把按鈕往下推
pub(super) const BLANK: &str = "—";
const CELL: f64 = 9.0;
const PROMPTS: [u32; 3] = [4, 16, 128];
const BITS: [u32; 2] = [4, 8];
const GROUPS: [u32; 4] = [4, 8, 16, 32];
const OUTLIERS: [u32; 3] = [7, 35, 70];
const INTENSITIES: [u32; 10] = [1, 5, 10, 20, 25, 40, 50, 60, 75, 100];

fn uint(value: &Value) -> Option<u32> {
    value.as_u64()?.try_into().ok()
}

pub(super) fn pick(key: &str, label: &str, values: &[u32], at: usize) -> Knob {
    Knob::Pick {
        key: key.into(),
        label: label.into(),
        options: values.iter().map(u32::to_string).collect(),
        at,
    }
}

pub(super) fn slide(key: &str, label: &str, lo: usize, hi: usize, v: usize) -> Knob {
    Knob::Slide {
        key: key.into(),
        label: label.into(),
        lo: lo as f64,
        hi: hi as f64,
        v: v as f64,
        step: 1.0,
        text: v.to_string(),
    }
}

pub(super) fn press(key: &str, label: &str) -> Knob {
    Knob::Press {
        key: key.into(),
        label: label.into(),
    }
}

pub(super) fn index(v: f64, max: usize) -> usize {
    v.round().clamp(0.0, max as f64) as usize
}

pub(super) fn saved(v: &Value, key: &str, default: usize, max: usize) -> usize {
    v[key]
        .as_u64()
        .map_or(default, |n| n.min(max as u64) as usize)
}

pub(super) fn message(w: f64, h: f64, c: &WaveColors, msg: &str) -> Vec<Prim> {
    let mut out = vec![];
    text(
        &mut out,
        msg,
        w / 2.0,
        h / 2.0,
        c.c.muted,
        TextAlign::Center,
    );
    out
}

fn readouts(labels: &[&str], values: &[f64], unit: &str, digits: usize) -> Vec<Line> {
    labels
        .iter()
        .zip(values)
        .map(|(label, value)| {
            line(
                label,
                format!("{} {unit}", num(*value, digits)),
                Tone::Plain,
            )
        })
        .collect()
}

pub(super) fn blank(labels: &[&str]) -> Vec<Line> {
    labels
        .iter()
        .map(|label| line(label, BLANK, Tone::Plain))
        .collect()
}

fn missing(labels: &[&str]) -> Vec<Line> {
    labels
        .iter()
        .map(|label| line(label, MISSING, Tone::Plain))
        .collect()
}

pub(super) fn seen(settings: String, parts: Vec<Part>) -> Vec<String> {
    let mut out = vec![settings];
    for line in parts.into_iter().flat_map(|part| part.lines) {
        let reading = format!("{} {}", line.label, line.value);
        if line.value != BLANK && !out.contains(&reading) {
            out.push(reading);
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct KvCache {
    // 放堆上：不然 math 的 Kind 整個被它撐大
    rows: Box<[[Option<[u32; 4]>; 33]; 3]>,
    prompt: usize,
    generate: usize,
    shown: bool,
}

impl KvCache {
    pub(super) fn new(params: &Value) -> Option<Self> {
        let mut rows = Box::new([[None; 33]; 3]);
        for row in params["rows"].as_array()? {
            let parsed = || {
                let prompt = uint(&row["prompt"])?;
                let p = PROMPTS.iter().position(|&v| v == prompt)?;
                let n = uint(&row["generate"])? as usize;
                let values = ["full_step", "cached_step", "full_total", "cached_total"]
                    .map(|key| uint(&row[key]));
                let [Some(full), Some(cached), Some(total), Some(cached_total)] = values else {
                    return None;
                };
                Some((p, n, [full, cached, total, cached_total]))
            };
            if let Some((p, n, values)) = parsed() {
                if let Some(place) = rows[p].get_mut(n) {
                    if place.replace(values).is_some() {
                        return None;
                    }
                }
            }
        }
        Some(Self {
            rows,
            prompt: 1,
            generate: 0,
            shown: false,
        })
    }

    fn values(&self, part: usize) -> Option<[f64; 2]> {
        let [full, cached, total, cached_total] = self.rows[self.prompt][self.generate]?;
        let values = match part {
            0 => [full, cached],
            _ => [total, cached_total],
        };
        Some(values.map(f64::from))
    }

    fn heading(&self) -> String {
        format!(
            "輸入 {}、已生成 {} token",
            PROMPTS[self.prompt], self.generate
        )
    }

    fn labels(part: usize) -> [&'static str; 2] {
        if part == 0 {
            ["本步重算", "本步快取"]
        } else {
            ["累計重算", "累計快取"]
        }
    }

    fn lines(&self, part: usize) -> Vec<Line> {
        let labels = Self::labels(part);
        self.values(part)
            .map_or_else(|| missing(&labels), |v| readouts(&labels, &v, "列／層", 0))
    }

    /// 這個輸入長度一路到底的最大值：長條和折線的滿格，換步數不換尺
    fn top(&self, series: usize) -> u32 {
        self.rows[self.prompt]
            .iter()
            .flatten()
            .map(|row| row[series])
            .max()
            .unwrap_or(0)
            .max(1)
    }

    /// 格子圖幾欄、一排格子要幾列（照這個輸入長度最多的位置數：按「下一個」不換高度）
    fn grid(&self, w: f64) -> (usize, usize) {
        let cols = (((w - 20.0) / CELL) as usize).max(1);
        (cols, (self.top(0) as usize).div_ceil(cols))
    }

    /// 一格一個位置的 K、V：重算整排都亮，快取只有新的亮、舊的淡淡留著
    fn cells(&self, w: f64, c: &WaveColors, [full, cached]: [f64; 2]) -> Vec<Prim> {
        let (cols, rows) = self.grid(w);
        let block = 20.0 + rows as f64 * CELL + 8.0;
        let mut out = vec![];
        text(
            &mut out,
            self.heading(),
            10.0,
            14.0,
            c.c.muted,
            TextAlign::Left,
        );
        let (full, cached) = (full as usize, cached as usize);
        for (i, (label, lit, color)) in [
            ("重算：每一格都再算", full, c.c.accent),
            ("快取：只算亮的", cached, c.z),
        ]
        .into_iter()
        .enumerate()
        {
            let top = 30.0 + i as f64 * block;
            text(&mut out, label, 10.0, top + 7.0, c.c.fg, TextAlign::Left);
            if full == 0 {
                text(
                    &mut out,
                    "還沒生成",
                    10.0,
                    top + 24.0,
                    c.c.muted,
                    TextAlign::Left,
                );
            }
            for at in 0..full {
                fill(
                    &mut out,
                    10.0 + (at % cols) as f64 * CELL,
                    top + 18.0 + (at / cols) as f64 * CELL,
                    CELL - 2.0,
                    CELL - 2.0,
                    if at + lit >= full { color } else { c.c.line },
                );
            }
        }
        out
    }

    fn history(&self, w: f64, c: &WaveColors) -> Vec<Prim> {
        let mut out = vec![];
        let left = 53.0;
        let right = w - 18.0;
        let top = 36.0;
        let bottom = 134.0;
        let axis = self.top(2).max(self.top(3));
        let x = |step| left + (right - left) * step as f64 / 32.0;
        let y = |value| bottom - (bottom - top) * f64::from(value) / f64::from(axis);
        text(
            &mut out,
            "累計投影列／層",
            10.0,
            14.0,
            c.c.muted,
            TextAlign::Left,
        );
        text(
            &mut out,
            "重算",
            right - 44.0,
            14.0,
            c.c.accent,
            TextAlign::Right,
        );
        text(&mut out, "快取（虛線）", right, 28.0, c.z, TextAlign::Right);
        text(
            &mut out,
            commas(axis),
            left - 5.0,
            top,
            c.c.muted,
            TextAlign::Right,
        );
        text(
            &mut out,
            "0",
            left - 5.0,
            bottom,
            c.c.muted,
            TextAlign::Right,
        );
        segment(&mut out, (left, top), (left, bottom), c.c.line, 1.0, false);
        segment(
            &mut out,
            (left, bottom),
            (right, bottom),
            c.c.line,
            1.0,
            false,
        );
        let rows = &self.rows[self.prompt][..=self.generate];
        for (series, color) in [(2, c.c.accent), (3, c.z)] {
            for (step, row) in rows.iter().enumerate() {
                let Some(row) = row else {
                    continue;
                };
                let point = (x(step), y(row[series]));
                if let Some(previous) = step.checked_sub(1).and_then(|i| rows[i]) {
                    segment(
                        &mut out,
                        (x(step - 1), y(previous[series])),
                        point,
                        color,
                        2.0,
                        series == 3,
                    );
                }
                if step == self.generate {
                    fill(&mut out, point.0 - 2.0, point.1 - 2.0, 4.0, 4.0, color);
                }
            }
        }
        text(
            &mut out,
            format!("已生成 {} token", self.generate),
            right,
            bottom + 16.0,
            c.c.muted,
            TextAlign::Right,
        );
        out
    }
}

impl Panel for KvCache {
    fn parts(&self) -> Vec<Part> {
        let knobs = || {
            vec![
                pick("prompt", "輸入 token", &PROMPTS, self.prompt),
                slide("generate", "已生成", 0, 32, self.generate),
                press("next", "下一個"),
            ]
        };
        (0..3)
            .map(|part| Part {
                knobs: knobs(),
                lines: if self.shown {
                    self.lines(part)
                } else {
                    blank(&Self::labels(part))
                },
            })
            .collect()
    }

    fn height(&self, part: usize, w: f64) -> f64 {
        match part {
            0 => 30.0 + 2.0 * (20.0 + self.grid(w).1 as f64 * CELL + 8.0),
            1 => 76.0,
            _ => 160.0,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, m: &dyn TextMeasurer) -> Vec<Prim> {
        let h = self.height(part, w);
        if !self.shown {
            return message(w, h, c, HIDDEN);
        }
        let Some(values) = self.values(part) else {
            return message(w, h, c, MISSING);
        };
        if part == 0 {
            return self.cells(w, c, values);
        }
        if part == 2 {
            return self.history(w, c);
        }
        let mut out = vec![];
        text(
            &mut out,
            self.heading(),
            10.0,
            14.0,
            c.c.muted,
            TextAlign::Left,
        );
        let axis = f64::from(self.top(2).max(self.top(3)));
        for (i, (label, color)) in [("重算", c.c.accent), ("快取", c.z)]
            .into_iter()
            .enumerate()
        {
            meter(
                &mut out,
                m,
                w,
                38.0 + i as f64 * 24.0,
                label,
                &commas(values[i] as u64),
                values[i] / axis,
                (c.c.fg, color, c.c.fg),
                40.0,
            );
        }
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "prompt" => self.prompt = index(v, PROMPTS.len() - 1),
            "generate" => self.generate = index(v, 32),
            "next" => self.generate = (self.generate + 1).min(32),
            _ => return,
        }
        self.shown = true;
    }

    fn save(&self) -> Value {
        json!({"prompt":self.prompt,"generate":self.generate,"shown":self.shown})
    }

    fn load(&mut self, v: &Value) {
        self.prompt = saved(v, "prompt", 1, PROMPTS.len() - 1);
        self.generate = saved(v, "generate", 0, 32);
        self.shown = v["shown"].as_bool().unwrap_or(false);
    }

    fn seen(&self) -> Vec<String> {
        seen(self.heading(), self.parts())
    }
}

#[derive(Clone, Debug, PartialEq)]
struct QuantRow {
    settings: [u32; 3],
    restored: [f64; 32],
    error: [f64; 32],
    scale_count: Option<u32>,
    avg_bits: f64,
    total_bytes: f64,
}

impl QuantRow {
    fn parse(v: &Value) -> Option<Self> {
        let row = Self {
            settings: [uint(&v["bits"])?, uint(&v["group"])?, uint(&v["outlier"])?],
            restored: serde_json::from_value(v["restored"].clone()).ok()?,
            error: serde_json::from_value(v["error"].clone()).ok()?,
            scale_count: uint(&v["scale_count"]).filter(|&count| count > 0),
            avg_bits: v["avg_bits"].as_f64()?,
            total_bytes: v["total_bytes"].as_f64()?,
        };
        let [bits, group, outlier] = row.settings;
        (BITS.contains(&bits)
            && GROUPS.contains(&group)
            && OUTLIERS.contains(&outlier)
            && row.avg_bits > 0.0
            && row.total_bytes > 0.0
            && row.error.iter().all(|&v| v >= 0.0))
        .then_some(row)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Quant {
    weights: [f64; 32],
    rows: Vec<QuantRow>,
    bits: usize,
    group: usize,
    outlier: usize,
    cell: usize,
    shown: bool,
}

impl Quant {
    pub(super) fn new(params: &Value) -> Option<Self> {
        let weights = serde_json::from_value(params["weights"].clone()).ok()?;
        let mut rows: Vec<QuantRow> = vec![];
        for row in params["rows"]
            .as_array()?
            .iter()
            .filter_map(QuantRow::parse)
        {
            if rows.iter().any(|other| other.settings == row.settings) {
                return None;
            }
            rows.push(row);
        }
        Some(Self {
            weights,
            rows,
            bits: 0,
            group: 3,
            outlier: 0,
            cell: 0,
            shown: false,
        })
    }

    fn original(&self, cell: usize) -> f64 {
        if cell == self.weights.len() - 1 {
            OUTLIERS[self.outlier].into()
        } else {
            self.weights[cell]
        }
    }

    fn selected(&self) -> Option<&QuantRow> {
        let settings = [BITS[self.bits], GROUPS[self.group], OUTLIERS[self.outlier]];
        self.rows.iter().find(|row| row.settings == settings)
    }

    fn heading(&self) -> String {
        format!(
            "{} 位元、每組 {} 格、末格 {}、第 {} 格",
            BITS[self.bits],
            GROUPS[self.group],
            OUTLIERS[self.outlier],
            self.cell + 1
        )
    }

    /// 讀數有哪幾列：舊資料沒有把數就不列，按前按後列數一樣
    fn labels(&self, part: usize) -> &'static [&'static str] {
        if part == 0 {
            &["原值", "還原值", "絕對誤差"]
        } else if self.rows.iter().any(|row| row.scale_count.is_some()) {
            &["權重容量", "含比例尺", "比例尺"]
        } else {
            &["權重容量", "含比例尺"]
        }
    }

    fn lines(&self, part: usize) -> Vec<Line> {
        let Some(row) = self.selected() else {
            return missing(self.labels(part));
        };
        if part == 0 {
            [
                ("原值", self.original(self.cell)),
                ("還原值", row.restored[self.cell]),
                ("絕對誤差", row.error[self.cell]),
            ]
            .map(|(label, v)| line(label, num(v, 6), Tone::Plain))
            .to_vec()
        } else {
            let mut lines = vec![
                line(
                    "權重容量",
                    format!("{} bytes", num(row.total_bytes, 6)),
                    Tone::Plain,
                ),
                line(
                    "含比例尺",
                    format!("{} 位元／權重", num(row.avg_bits, 6)),
                    Tone::Plain,
                ),
            ];
            if let Some(count) = row.scale_count {
                lines.push(line("比例尺", format!("{count} 把"), Tone::Plain));
            }
            lines
        }
    }

    fn weights_plot(&self, w: f64, c: &WaveColors, row: &QuantRow) -> Vec<Prim> {
        let left = 10.0;
        let col = (w - 2.0 * left) / 32.0;
        let axis = self
            .weights
            .iter()
            .chain(&row.restored)
            .map(|v| v.abs())
            .fold(f64::from(OUTLIERS[self.outlier]), f64::max);
        let mut out = vec![];
        let zero = 70.0;
        fill(
            &mut out,
            left + col * self.cell as f64,
            26.0,
            col,
            85.0,
            c.c.line,
        );
        for i in (0..32).step_by(GROUPS[self.group] as usize) {
            let x = left + col * i as f64;
            segment(&mut out, (x, 26.0), (x, 110.0), c.c.muted, 1.0, true);
        }
        segment(
            &mut out,
            (left, zero),
            (w - left, zero),
            c.c.muted,
            1.0,
            false,
        );
        text(&mut out, "原值", left, 14.0, c.c.accent, TextAlign::Left);
        text(&mut out, "還原值", w - left, 14.0, c.z, TextAlign::Right);
        for (i, &restored) in row.restored.iter().enumerate() {
            for (offset, value, color) in
                [(0.30, self.original(i), c.c.accent), (0.70, restored, c.z)]
            {
                let x = left + col * (i as f64 + offset);
                let y = zero - 38.0 * (value / axis);
                segment(&mut out, (x, zero), (x, y), color, 2.0, false);
            }
        }
        self.zoom_plot(&mut out, w, c, row);
        out
    }

    /// 拿掉末格離群值、只看小值；原本不是零、還原後變成零的格塗紅底
    fn zoom_plot(&self, out: &mut Vec<Prim>, w: f64, c: &WaveColors, row: &QuantRow) {
        let left = 10.0;
        let col = (w - 2.0 * left) / 32.0;
        let small = self.weights.len() - 1;
        let axis = self.weights[..small]
            .iter()
            .chain(&row.restored[..small])
            .map(|v| v.abs())
            .fold(1.0, f64::max);
        let zero = 185.0;
        text(
            out,
            "放大看小值（不含末格）",
            left,
            132.0,
            c.c.muted,
            TextAlign::Left,
        );
        let mut gone = false;
        for i in 0..small {
            let x = left + col * i as f64;
            if self.weights[i] != 0.0 && row.restored[i] == 0.0 {
                gone = true;
                fill(out, x, 145.0, col, 80.0, mix(c.c.line, c.x, 0.55));
            } else if i == self.cell {
                fill(out, x, 145.0, col, 80.0, c.c.line);
            }
            for (offset, value, color) in [
                (0.30, self.weights[i], c.c.accent),
                (0.70, row.restored[i], c.z),
            ] {
                let x = x + col * offset;
                let y = zero - 36.0 * (value / axis);
                segment(out, (x, zero), (x, y), color, 2.0, false);
            }
        }
        segment(out, (left, zero), (w - left, zero), c.c.muted, 1.0, false);
        let caption = if gone {
            "紅底：原本不是零，還原後變成零"
        } else {
            "沒有小值被量化成零"
        };
        text(out, caption, left, 240.0, c.c.fg, TextAlign::Left);
    }
}

impl Panel for Quant {
    fn parts(&self) -> Vec<Part> {
        (0..2)
            .map(|part| {
                let mut knobs = vec![
                    pick("bits", "權重位元", &BITS, self.bits),
                    pick("group", "每組格數", &GROUPS, self.group),
                    pick("outlier", "末格離群值", &OUTLIERS, self.outlier),
                    press("show", "看比較"),
                ];
                if part == 0 {
                    knobs.push(slide("cell", "看的格", 1, 32, self.cell + 1));
                }
                Part {
                    knobs,
                    lines: if self.shown {
                        self.lines(part)
                    } else {
                        blank(self.labels(part))
                    },
                }
            })
            .collect()
    }

    fn height(&self, part: usize, _: f64) -> f64 {
        if part == 0 {
            252.0
        } else {
            76.0
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, m: &dyn TextMeasurer) -> Vec<Prim> {
        let h = self.height(part, w);
        if !self.shown {
            return message(w, h, c, HIDDEN);
        }
        let Some(row) = self.selected() else {
            return message(w, h, c, MISSING);
        };
        if part == 0 {
            return self.weights_plot(w, c, row);
        }
        // 同一組分法、同一個離群值，4 和 8 位元並排
        let mut out = vec![];
        text(
            &mut out,
            "32 個權重，容量未計對齊",
            10.0,
            14.0,
            c.c.muted,
            TextAlign::Left,
        );
        let axis = self.rows.iter().map(|r| r.total_bytes).fold(1.0, f64::max);
        for (i, bits) in BITS.into_iter().enumerate() {
            let settings = [bits, GROUPS[self.group], OUTLIERS[self.outlier]];
            let bytes = self
                .rows
                .iter()
                .find(|r| r.settings == settings)
                .map(|r| r.total_bytes);
            let now = bits == row.settings[0];
            meter(
                &mut out,
                m,
                w,
                38.0 + i as f64 * 24.0,
                &format!("{bits} 位元"),
                &bytes.map_or_else(|| BLANK.into(), |b| format!("{} bytes", num(b, 6))),
                bytes.unwrap_or(0.0) / axis,
                if now {
                    (c.c.fg, c.c.accent, c.c.fg)
                } else {
                    (c.c.muted, c.c.line, c.c.muted)
                },
                56.0,
            );
        }
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "bits" => self.bits = index(v, BITS.len() - 1),
            "group" => self.group = index(v, GROUPS.len() - 1),
            "outlier" => self.outlier = index(v, OUTLIERS.len() - 1),
            "cell" => self.cell = index(v - 1.0, 31),
            "show" => {}
            _ => return,
        }
        self.shown = true;
    }

    fn save(&self) -> Value {
        json!({"bits":self.bits,"group":self.group,"outlier":self.outlier,"cell":self.cell,"shown":self.shown})
    }

    fn load(&mut self, v: &Value) {
        self.bits = saved(v, "bits", 0, BITS.len() - 1);
        self.group = saved(v, "group", 3, GROUPS.len() - 1);
        self.outlier = saved(v, "outlier", 0, OUTLIERS.len() - 1);
        self.cell = saved(v, "cell", 0, 31);
        self.shown = v["shown"].as_bool().unwrap_or(false);
    }

    fn seen(&self) -> Vec<String> {
        seen(self.heading(), self.parts())
    }
}

const ROOF_LABELS: [&str; 3] = ["算力上限", "頻寬上限", "理論上限"];
const CONTEXTS: [u32; 4] = [1024, 2048, 4096, 8192];
const HEADS: [u32; 4] = [1, 2, 4, 8];

/// 屋頂線圖的兩條軸：`[左, 上, 右, 下]`。LLM 課的小工具和 [`roof_chart`] 共用
fn axes(out: &mut Vec<Prim>, [left, top, right, bottom]: [f64; 4], c: &WaveColors) {
    segment(out, (left, top), (left, bottom), c.c.line, 1.0, false);
    segment(out, (left, bottom), (right, bottom), c.c.line, 1.0, false);
}

/// 一條折線：相鄰兩點都有值才連；`dot` 是第幾點畫小方塊
fn curve(
    out: &mut Vec<Prim>,
    points: &[Option<(f64, f64)>],
    (color, width, dash): (u32, f64, bool),
    dot: Option<usize>,
) {
    let mut before = None;
    for (i, &point) in points.iter().enumerate() {
        if let Some(p) = point {
            if let Some(prev) = before {
                segment(out, prev, p, color, width, dash);
            }
            if dot == Some(i) {
                fill(out, p.0 - 2.0, p.1 - 2.0, 4.0, 4.0, color);
            }
        }
        before = point;
    }
}

/// [`roof_chart`] 的軸固定（10 的幾次方）：換機器、撥旋鈕時看得出屋頂和點在動
const ROOF_X: (f64, f64) = (-1.0, 4.0);
const ROOF_Y: (f64, f64) = (9.0, 14.0);

/// 左、上、右、下
type Area = [f64; 4];

fn overlaps(a: Area, b: Area) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// 線段有沒有穿過框
fn crosses((a, b): ((f64, f64), (f64, f64)), r: Area) -> bool {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (mut from, mut to) = (0.0f64, 1.0f64);
    for (p, q) in [
        (-dx, a.0 - r[0]),
        (dx, r[2] - a.0),
        (-dy, a.1 - r[1]),
        (dy, r[3] - a.1),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return false;
            }
        } else if p < 0.0 {
            from = from.max(q / p);
        } else {
            to = to.min(q / p);
        }
    }
    from <= to
}

fn text_area(m: &dyn TextMeasurer, s: &str, x: f64, y: f64, align: TextAlign) -> Area {
    let w = m.measure(s, &make_font(FONT, "sans-serif", None)).width;
    let left = match align {
        TextAlign::Right => x - w,
        TextAlign::Center => x - w / 2.0,
        _ => x,
    };
    [left, y - FONT / 2.0, left + w, y + FONT / 2.0]
}

/// 圖裡會移動的字：照順序試幾個位置，放第一個不壓字、不壓線的
struct Spots<'a> {
    m: &'a dyn TextMeasurer,
    room: Area,
    taken: Vec<Area>,
    lines: [((f64, f64), (f64, f64)); 3],
}

impl Spots<'_> {
    fn free(&self, a: Area) -> bool {
        let r = self.room;
        a[0] >= r[0]
            && a[1] >= r[1]
            && a[2] <= r[2]
            && a[3] <= r[3]
            && !self.taken.iter().any(|t| overlaps(*t, a))
            && !self.lines.iter().any(|l| crosses(*l, a))
    }

    /// 想放的位置都不行就一行一行往上下找
    fn place(&mut self, out: &mut Vec<Prim>, s: &str, at: &[(f64, f64, TextAlign)], color: u32) {
        let shifted = at.iter().flat_map(|&(x, y, align)| {
            (1..12).flat_map(move |n| {
                let d = f64::from(n) * (FONT + 2.0);
                [(x, y + d, align), (x, y - d, align)]
            })
        });
        let found = (at.iter().copied().chain(shifted))
            .find(|&(x, y, align)| self.free(text_area(self.m, s, x, y, align)));
        if let Some((x, y, align)) = found.or_else(|| at.first().copied()) {
            self.taken.push(text_area(self.m, s, x, y, align));
            text(out, s, x, y, color, align);
        }
    }
}

/// 屋頂線圖（模型設計台「瓶頸」、晶片課）：橫軸算術強度、縱軸每秒幾次運算，兩軸都是對數。
/// 折線 = min(頻寬 × 強度, 算力)；兩個點是讀提示、寫一個字。平衡點和兩個點的數字都是
/// [`Config::roof`] 給的，這裡只擺位置。`h` 240 左右最剛好；手機 360 寬放得下。
pub fn roof_chart(
    roof: &Limit,
    machine: Machine,
    w: f64,
    h: f64,
    c: &WaveColors,
    m: &dyn TextMeasurer,
) -> Vec<Prim> {
    let [left, top, right, bottom] = [42.0, 28.0, w - 10.0, h - 40.0];
    if !(right - left >= 40.0 && bottom - top >= 40.0) {
        return vec![];
    }
    let (peak, bandwidth) = (machine.tflops * 1e12, machine.gbps * 1e9);
    let at = |v: f64, (lo, hi): (f64, f64)| (v.log10().clamp(lo, hi) - lo) / (hi - lo);
    let px = |i: f64| left + at(i, ROOF_X) * (right - left);
    let py = |v: f64| bottom - at(v, ROOF_Y) * (bottom - top);
    let mut out = vec![];
    let mut taken = vec![];
    for (n, name) in ["0.1", "1", "10", "100", "1000", "1萬"].iter().enumerate() {
        let x = px(10f64.powi(n as i32 - 1));
        segment(&mut out, (x, top), (x, bottom), c.c.line, 0.5, false);
        // 頭尾兩個往裡靠：才不會出界、跟縱軸的刻度擠在一起
        let align = match n {
            0 => TextAlign::Left,
            5 => TextAlign::Right,
            _ => TextAlign::Center,
        };
        text(&mut out, *name, x, bottom + 13.0, c.c.muted, align);
    }
    for (n, name) in ["1G", "10G", "100G", "1T", "10T", "100T"]
        .iter()
        .enumerate()
    {
        let y = py(10f64.powi(n as i32 + 9));
        segment(&mut out, (left, y), (right, y), c.c.line, 0.5, false);
        text(&mut out, *name, left - 5.0, y, c.c.muted, TextAlign::Right);
    }
    axes(&mut out, [left, top, right, bottom], c);
    let who = format!("{}（假設的速度）", machine.name);
    for (s, x, y, align) in [
        ("每秒運算次數", 4.0, 11.0, TextAlign::Left),
        (who.as_str(), w - 4.0, 11.0, TextAlign::Right),
        (
            "算術強度（運算／byte）→",
            w - 4.0,
            bottom + 29.0,
            TextAlign::Right,
        ),
    ] {
        text(&mut out, s, x, y, c.c.muted, align);
    }

    // 屋頂：斜的是頻寬、平的是算力
    let low = 10f64.powf(ROOF_X.0);
    let start = (px(low), py(bandwidth * low));
    let knee = (px(roof.ridge), py(peak));
    let end = (right, knee.1);
    let foot = (knee.0, bottom);
    segment(&mut out, knee, foot, c.c.muted, 1.0, true);
    let line = [Some(start), Some(knee), Some(end)];
    curve(&mut out, &line, (c.c.fg, 2.5, false), None);

    // 兩個點：實際跑到幾次 = 運算 ÷ 秒
    let dots: Vec<_> = [
        (&roof.prefill, "讀提示", c.c.accent),
        (&roof.decode, "寫一個字", c.z),
    ]
    .into_iter()
    .filter(|(l, ..)| l.secs > 0.0 && l.intensity().is_finite())
    .map(|(l, name, color): (&Load, _, _)| {
        let p = (px(l.intensity()), py(l.flops / l.secs));
        (p, name, color, l.intensity() < roof.ridge)
    })
    .collect();
    for &((x, y), _, color, _) in &dots {
        out.push(Prim::Fill {
            path: vec![PathOp::Arc(x, y, 5.0, 0.0, std::f64::consts::TAU, false)],
            color: css(color),
        });
        taken.push([x - 5.0, y - 5.0, x + 5.0, y + 5.0]);
    }

    let mut spots = Spots {
        m,
        // 屋頂快頂到上緣時，平衡點的字寫進上面留白
        room: [left, 18.0, w - 2.0, bottom],
        taken,
        lines: [(start, knee), (knee, end), (knee, foot)],
    };
    let (x, y) = knee;
    spots.place(
        &mut out,
        &format!("平衡點 {:.1}", roof.ridge),
        &[
            (x, y - 12.0, TextAlign::Center),
            (x + 6.0, y + 15.0, TextAlign::Left),
        ],
        c.c.fg,
    );
    for ((x, y), name, color, slope) in dots {
        // 斜線的左上、平線的下面是空的
        let below = (x, y + 16.0, TextAlign::Center);
        let choices = if slope {
            [
                (x - 8.0, y - 10.0, TextAlign::Right),
                (x + 10.0, y + 10.0, TextAlign::Left),
                below,
            ]
        } else {
            [
                below,
                (x + 3.0, y + 16.0, TextAlign::Left),
                (x - 3.0, y + 16.0, TextAlign::Right),
            ]
        };
        spots.place(&mut out, name, &choices, color);
    }
    spots.place(
        &mut out,
        "卡在算力",
        &[
            (right, knee.1 - 12.0, TextAlign::Right),
            (right, knee.1 + 36.0, TextAlign::Right),
        ],
        c.c.muted,
    );
    // 斜線右下方
    let under = [0.55, 0.35, 0.75, 0.15].map(|t| {
        let x = start.0 + (knee.0 - start.0) * t;
        let y = start.1 + (knee.1 - start.1) * t;
        (x + 11.0, y + 15.0, TextAlign::Left)
    });
    spots.place(&mut out, "卡在頻寬", &under, c.c.muted);
    out
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Roof {
    config: Config,
    batch: u32,
    peak: f64,
    bandwidth: f64,
    rows: [Option<[f64; 3]>; 10],
    context: usize,
    heads: usize,
    intensity: usize,
    show_capacity: bool,
    show_roof: bool,
}

impl Roof {
    pub(super) fn new(params: &Value) -> Option<Self> {
        let layers = uint(&params["layers"])?;
        let head_dim = uint(&params["head_dim"])?;
        let kv_bits = uint(&params["bytes"])?.checked_mul(8)?;
        let batch = uint(&params["batch"])?;
        let peak = params["peak_tflops"].as_f64()?;
        let bandwidth = params["bandwidth_gbs"].as_f64()?;
        if [layers, head_dim, kv_bits, batch].contains(&0) || peak <= 0.0 || bandwidth <= 0.0 {
            return None;
        }
        let heads = uint(&params["kv_heads"])?;
        let context = uint(&params["context"])?;
        let intensity = uint(&params["intensity"])?;
        let config = Config {
            layers,
            heads,
            width: heads.checked_mul(head_dim)?,
            kv: heads,
            context,
            kv_bits,
            mla: 0,
            window: 0,
            ..PRESETS[0].config
        };
        let mut rows = [None; 10];
        for row in params["rows"].as_array()? {
            let Some(i) =
                uint(&row["intensity"]).and_then(|n| INTENSITIES.iter().position(|&v| v == n))
            else {
                continue;
            };
            let [Some(compute), Some(memory), Some(limit)] =
                ["compute_tflops", "memory_tflops", "limit_tflops"].map(|key| row[key].as_f64())
            else {
                continue;
            };
            if [compute, memory, limit].iter().all(|&v| v > 0.0)
                && rows[i].replace([compute, memory, limit]).is_some()
            {
                return None;
            }
        }
        Some(Self {
            config,
            batch,
            peak,
            bandwidth,
            rows,
            context: CONTEXTS.iter().position(|&n| n == context)?,
            heads: HEADS.iter().position(|&n| n == heads)?,
            intensity: INTENSITIES.iter().position(|&n| n == intensity)?,
            show_capacity: false,
            show_roof: false,
        })
    }

    fn capacity(&self) -> [u128; 2] {
        let cfg = Config {
            kv: HEADS[self.heads],
            context: CONTEXTS[self.context],
            ..self.config
        };
        [cfg.kv_token(), cfg.kv_full() * u128::from(self.batch)]
    }

    fn capacity_lines(&self) -> Vec<Line> {
        let [token, total] = self.capacity().map(|n| n as f64);
        vec![
            line(
                "每 token",
                format!("{} KiB", num(token / 1024.0, 3)),
                Tone::Plain,
            ),
            line(
                "整批快取",
                format!("{} MiB", num(total / 1_048_576.0, 3)),
                Tone::Plain,
            ),
        ]
    }

    fn roof_lines(&self) -> Vec<Line> {
        self.rows[self.intensity].map_or_else(
            || missing(&ROOF_LABELS),
            |values| readouts(&ROOF_LABELS, &values, "TFLOP/s", 3),
        )
    }

    fn capacity_heading(&self) -> String {
        format!(
            "{} token、{} 個 KV 頭、批次 {}",
            CONTEXTS[self.context], HEADS[self.heads], self.batch
        )
    }

    fn roof_plot(&self, w: f64, c: &WaveColors) -> Vec<Prim> {
        let mut out = vec![];
        let left = 51.0;
        let right = w - 16.0;
        let top = 42.0;
        let bottom = 142.0;
        let axis = self
            .rows
            .iter()
            .flatten()
            .flatten()
            .copied()
            .fold(1.0, f64::max);
        let x = |i: usize| left + (right - left) * f64::from(INTENSITIES[i]) / 100.0;
        let y = |v: f64| bottom - (bottom - top) * (v / axis);
        let selected = x(self.intensity);
        text(&mut out, "假設硬體", 10.0, 14.0, c.c.muted, TextAlign::Left);
        text(
            &mut out,
            format!(
                "{} TFLOP/s・{} GB/s",
                num(self.peak, 3),
                num(self.bandwidth, 3)
            ),
            right,
            14.0,
            c.c.muted,
            TextAlign::Right,
        );
        axes(&mut out, [left, top, right, bottom], c);
        segment(
            &mut out,
            (selected, top),
            (selected, bottom),
            c.c.muted,
            1.0,
            true,
        );
        text(
            &mut out,
            num(axis, 2),
            left - 6.0,
            top,
            c.c.muted,
            TextAlign::Right,
        );
        text(
            &mut out,
            "0",
            left - 6.0,
            bottom,
            c.c.muted,
            TextAlign::Right,
        );
        text(
            &mut out,
            format!("{} FLOP/byte", INTENSITIES[self.intensity]),
            selected.clamp(64.0, w - 64.0),
            bottom + 16.0,
            c.c.fg,
            TextAlign::Center,
        );
        let colors = [c.c.accent, c.z, c.c.fg];
        for (series, color) in colors.into_iter().enumerate() {
            let points: Vec<_> = (self.rows.iter().enumerate())
                .map(|(i, row)| row.map(|row| (x(i), y(row[series]))))
                .collect();
            let width = if series == 2 { 2.5 } else { 1.5 };
            let style = (color, width, series != 2);
            curve(&mut out, &points, style, Some(self.intensity));
        }
        let legend = [left - 41.0, w / 2.0 - 30.0, right - 60.0];
        for ((label, x), color) in ROOF_LABELS.iter().zip(legend).zip(colors) {
            text(&mut out, *label, x, 180.0, color, TextAlign::Left);
        }
        out
    }
}

impl Panel for Roof {
    fn parts(&self) -> Vec<Part> {
        vec![
            Part {
                knobs: vec![
                    pick("context", "上下文 token", &CONTEXTS, self.context),
                    pick("heads", "KV 頭數", &HEADS, self.heads),
                    press("show_capacity", "看容量"),
                ],
                lines: if self.show_capacity {
                    self.capacity_lines()
                } else {
                    blank(&["每 token", "整批快取"])
                },
            },
            Part {
                knobs: vec![
                    pick("intensity", "FLOP/byte", &INTENSITIES, self.intensity),
                    press("show_roof", "看理論上限"),
                ],
                lines: if self.show_roof {
                    self.roof_lines()
                } else {
                    blank(&ROOF_LABELS)
                },
            },
        ]
    }

    fn height(&self, part: usize, _: f64) -> f64 {
        if part == 0 {
            56.0
        } else {
            192.0
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, m: &dyn TextMeasurer) -> Vec<Prim> {
        if part == 0 && self.show_capacity {
            let lines = self.capacity_lines();
            let [_, total] = self.capacity();
            let max = Config {
                kv: HEADS[HEADS.len() - 1],
                context: CONTEXTS[CONTEXTS.len() - 1],
                ..self.config
            }
            .kv_full()
                * u128::from(self.batch);
            let mut out = vec![];
            text(
                &mut out,
                self.capacity_heading(),
                10.0,
                14.0,
                c.c.muted,
                TextAlign::Left,
            );
            meter(
                &mut out,
                m,
                w,
                38.0,
                "整批",
                &lines[1].value,
                total as f64 / max as f64,
                (c.c.fg, c.c.accent, c.c.fg),
                40.0,
            );
            out
        } else if part == 1 && self.show_roof {
            self.roof_plot(w, c)
        } else {
            message(w, self.height(part, w), c, HIDDEN)
        }
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "context" => self.context = index(v, CONTEXTS.len() - 1),
            "heads" => self.heads = index(v, HEADS.len() - 1),
            "intensity" => self.intensity = index(v, INTENSITIES.len() - 1),
            "show_capacity" | "show_roof" => {}
            _ => return,
        }
        match key {
            "context" | "heads" | "show_capacity" => self.show_capacity = true,
            _ => self.show_roof = true,
        }
    }

    fn save(&self) -> Value {
        json!({"context":self.context,"heads":self.heads,"intensity":self.intensity,
               "show_capacity":self.show_capacity,"show_roof":self.show_roof})
    }

    fn load(&mut self, v: &Value) {
        self.context = saved(v, "context", self.context, CONTEXTS.len() - 1);
        self.heads = saved(v, "heads", self.heads, HEADS.len() - 1);
        self.intensity = saved(v, "intensity", self.intensity, INTENSITIES.len() - 1);
        self.show_capacity = v["show_capacity"].as_bool().unwrap_or(false);
        self.show_roof = v["show_roof"].as_bool().unwrap_or(false);
    }

    fn seen(&self) -> Vec<String> {
        seen(
            format!(
                "{}；{} FLOP/byte（假設硬體）",
                self.capacity_heading(),
                INTENSITIES[self.intensity]
            ),
            self.parts(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nook_core::llm::{MAC, PHONE};

    fn fresh(kind: &str, params: &Value, parts: usize) -> Math {
        let m = Math::new(kind, params).unwrap();
        let before: Vec<usize> = m.parts().iter().map(|p| p.lines.len()).collect();
        assert!(m
            .parts()
            .iter()
            .flat_map(|p| &p.lines)
            .all(|l| l.value == BLANK));
        assert_eq!(m.seen().len(), 1);
        super::super::tests::clean(&m, parts);
        // 按下去讀數列數不變，按鈕不會被推走
        for key in ["next", "show", "show_capacity", "show_roof"] {
            let mut pressed = m.clone();
            pressed.set(key, 1.0);
            let after: Vec<usize> = pressed.parts().iter().map(|p| p.lines.len()).collect();
            assert_eq!(after, before, "{kind} {key}");
        }
        m
    }

    fn reopened(kind: &str, params: &Value, parts: usize, m: &Math) {
        super::super::tests::clean(m, parts);
        let mut reopened = Math::new(kind, params).unwrap();
        reopened.load(&m.save());
        assert_eq!(&reopened, m);
        assert!(!reopened.seen().is_empty());
    }

    #[test]
    fn cache_uses_selected_rows_and_skips_missing() {
        let params = json!({"rows":[
            {"prompt":16,"generate":1,"full_step":16,"cached_step":16,"full_total":16,"cached_total":16},
            {"prompt":16,"generate":2,"full_step":17,"cached_step":1,"full_total":33,"cached_total":17},
            {"prompt":16,"generate":32,"full_step":47,"cached_step":1,"full_total":1008,"cached_total":47}
        ]});
        let mut m = fresh("kvcache", &params, 3);
        m.set("next", 1.0);
        assert_eq!(m.parts()[0].lines[1].value, "16 列／層");
        m.set("next", 1.0);
        assert_eq!(m.parts()[1].lines[0].value, "33 列／層");
        m.set("next", 1.0);
        assert_eq!(m.parts()[1].lines[0].value, MISSING);
        m.set("generate", 32.0);
        m.set("next", 1.0);
        assert_eq!(m.parts()[2].lines[1].value, "47 列／層");
        reopened("kvcache", &params, 3, &m);
    }

    #[test]
    fn quant_reads_precision_capacity_and_last_weight() {
        let mut restored = vec![0.0; 32];
        restored[31] = 70.0;
        let mut error = vec![2.0; 32];
        error[31] = 0.0;
        let params = json!({"weights":vec![2.0;32], "rows":[{
            "bits":4,"group":32,"outlier":70,"restored":restored,"error":error,
            "scale_count":1,"avg_bits":4.5,"total_bytes":18
        }]});
        let mut m = fresh("quant", &params, 2);
        m.set("show", 1.0);
        assert_eq!(m.parts()[0].lines[0].value, MISSING);
        m.set("outlier", 2.0);
        assert_eq!(m.parts()[0].lines[2].value, "2");
        m.set("cell", 32.0);
        assert_eq!(m.parts()[0].lines[0].value, "70");
        assert_eq!(m.parts()[0].lines[2].value, "0");
        assert_eq!(m.parts()[1].lines[0].value, "18 bytes");
        assert_eq!(m.parts()[1].lines[1].value, "4.5 位元／權重");
        assert_eq!(m.parts()[1].lines[2].value, "1 把");
        reopened("quant", &params, 2, &m);

        let mut older = params.clone();
        older["rows"][0]
            .as_object_mut()
            .unwrap()
            .remove("scale_count");
        let mut old = fresh("quant", &older, 2);
        old.load(&m.save());
        assert_eq!(old.parts()[1].lines, m.parts()[1].lines[..2]);
        reopened("quant", &older, 2, &old);
    }

    #[test]
    fn roof_keeps_hardware_assumptions_and_capacity_in_sync() {
        let params = json!({"layers":32,"head_dim":128,"kv_heads":8,"bytes":2,"context":2048,"batch":4,
        "peak_tflops":20,"bandwidth_gbs":400,"intensity":10,"rows":[
            {"intensity":10,"compute_tflops":20,"memory_tflops":4,"limit_tflops":4},
            {"intensity":100,"compute_tflops":20,"memory_tflops":40,"limit_tflops":20}
        ]});
        let mut m = fresh("roof", &params, 2);
        m.set("show_capacity", 1.0);
        assert_eq!(m.parts()[0].lines[0].value, "128 KiB");
        assert_eq!(m.parts()[0].lines[1].value, "1024 MiB");
        m.set("context", 2.0);
        m.set("heads", 2.0);
        assert_eq!(m.parts()[0].lines[0].value, "64 KiB");
        assert_eq!(m.parts()[0].lines[1].value, "1024 MiB");
        m.set("show_roof", 1.0);
        assert_eq!(m.parts()[1].lines[2].value, "4 TFLOP/s");
        m.set("intensity", 8.0);
        assert_eq!(m.parts()[1].lines[0].value, MISSING);
        m.set("intensity", 9.0);
        assert_eq!(m.parts()[1].lines[2].value, "20 TFLOP/s");
        reopened("roof", &params, 2, &m);
    }

    struct Em;
    impl TextMeasurer for Em {
        fn measure(&self, s: &str, _: &str) -> qt_chart::render::text::TextMetrics {
            let w: f64 = (s.chars())
                .map(|c| if c.is_ascii() { 0.6 } else { 1.0 })
                .sum();
            qt_chart::render::text::TextMetrics {
                width: w * FONT,
                ascent: 9.0,
                descent: 3.0,
            }
        }
    }

    fn roofs() -> Vec<(Limit, Machine)> {
        let mut out = vec![];
        for p in PRESETS {
            for context in [1u32, 64, 1024, 8192] {
                for bits in [4, 16] {
                    let c = Config {
                        context,
                        bits,
                        ..p.config
                    };
                    out.extend([MAC, PHONE].map(|m| (c.roof(m), m)));
                }
            }
        }
        // 點跑到兩端、疊在一起、貼著平衡點
        let base = out[0].0;
        let load = |i: f64| Load {
            flops: i * 1e9,
            bytes: 1e9,
            secs: (i * 1e9 / (MAC.tflops * 1e12)).max(1e9 / (MAC.gbps * 1e9)),
        };
        for a in [
            0.01, 0.1, 1.0, 30.0, 68.0, 69.4, 75.0, 500.0, 10000.0, 1000000.0,
        ] {
            for b in [a, a * 1.3, 0.5, 69.0, 80.0] {
                let r = Limit {
                    prefill: load(a),
                    decode: load(b),
                    ..base
                };
                out.push((r, MAC));
            }
        }
        out
    }

    // mutation：字固定放一個位置、不閃線 → 疊在一起或壓到折線就紅
    #[test]
    fn 屋頂線圖的字不壓字也不壓線() {
        for (roof, m) in roofs() {
            for (w, h) in [(328.0, 240.0), (360.0, 240.0), (720.0, 300.0)] {
                let out = roof_chart(&roof, m, w, h, &crate::chip_theme::WAVE, &Em);
                let words: Vec<_> = (out.iter())
                    .filter_map(|p| match p {
                        Prim::Text {
                            text, x, y, align, ..
                        } => Some((text.clone(), text_area(&Em, text, *x, *y, *align))),
                        _ => None,
                    })
                    .collect();
                let thick: Vec<_> = (out.iter())
                    .filter_map(|p| match p {
                        Prim::Stroke { path, width, .. } if *width > 2.0 => {
                            match (&path[0], &path[1]) {
                                (PathOp::MoveTo(a, b), PathOp::LineTo(c, d)) => {
                                    Some(((*a, *b), (*c, *d)))
                                }
                                _ => None,
                            }
                        }
                        _ => None,
                    })
                    .collect();
                assert_eq!(thick.len(), 2);
                let ridge = format!("平衡點 {:.1}", roof.ridge);
                for name in ["卡在頻寬", "卡在算力", "讀提示", "寫一個字", &ridge] {
                    assert!(words.iter().any(|(t, _)| t == name), "缺 {name}");
                }
                for (i, (s, a)) in words.iter().enumerate() {
                    let inside = a[0] >= 0.0 && a[2] <= w && a[1] >= 0.0 && a[3] <= h;
                    assert!(inside, "error {w} {s} 出界 {a:?}");
                    for (t, b) in &words[i + 1..] {
                        assert!(
                            !overlaps(*a, *b),
                            "error {w} {} {s} 疊到 {t} {a:?} {b:?}",
                            m.name
                        );
                    }
                    for l in &thick {
                        assert!(
                            !crosses(*l, *a),
                            "error {w} {} {s} 壓到折線 {a:?} {l:?} {:.1}",
                            m.name,
                            roof.ridge
                        );
                    }
                }
            }
        }
    }

    // mutation：點不照強度放、換機器屋頂不動 → 紅
    #[test]
    fn 屋頂線圖的點跟著數字走() {
        let c = PRESETS[0].config;
        let dots = |m: Machine| -> Vec<(f64, f64)> {
            roof_chart(&c.roof(m), m, 360.0, 240.0, &crate::chip_theme::WAVE, &Em)
                .into_iter()
                .filter_map(|p| match p {
                    Prim::Fill { path, .. } => match path[0] {
                        PathOp::Arc(x, y, ..) => Some((x, y)),
                        _ => None,
                    },
                    _ => None,
                })
                .collect()
        };
        let (mac, phone) = (dots(MAC), dots(PHONE));
        assert_eq!(mac.len(), 2);
        assert_ne!(mac, phone);
    }

    /// 看樣子：NOOK_ROOF_SVG=<資料夾> cargo test -p nook-draw 畫屋頂樣張 -- --ignored
    #[test]
    #[ignore]
    fn 畫屋頂樣張() {
        use qt_chart::render::svg::{svg, Layer};
        let Some(dir) = std::env::var_os("NOOK_ROOF_SVG") else {
            return;
        };
        let dark = crate::chip_theme::WAVE;
        let light = WaveColors {
            c: crate::stats::Colors {
                bg: 0xfbfaf7,
                fg: 0x22201d,
                muted: 0x77716a,
                line: 0xe4e0d8,
                accent: 0x8a5a2b,
            },
            x: 0xc62828,
            z: 0xb77900,
        };
        for (name, theme, m, w, h) in [
            ("dark-360-mac", &dark, MAC, 360.0, 240.0),
            ("light-360-phone", &light, PHONE, 360.0, 240.0),
            ("light-720-mac", &light, MAC, 720.0, 300.0),
            ("dark-720-phone", &dark, PHONE, 720.0, 300.0),
        ] {
            let p = roof_chart(&PRESETS[0].config.roof(m), m, w, h, theme, &Em);
            let layer = Layer {
                origin: (0.0, 0.0),
                clip: (0.0, 0.0, w, h),
                prims: &p,
            };
            let s = svg(w, h, 1.0, &css(theme.c.bg), &[layer]);
            let file = std::path::Path::new(&dir).join(format!("roof-{name}.svg"));
            std::fs::write(file, s).unwrap();
        }
    }
}
