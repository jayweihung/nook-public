//! 兩組等候時間和整批產量（serve-2）。所有測值直接取自 build.params。
use super::*;

const PROMPTS: [u32; 2] = [16, 128];
const BATCHES: [u32; 2] = [1, 4];
const LABELS: [[&str; 2]; 2] = [["首字時間", "後續間隔"], ["整批產量", "峰值顯存"]];
const UNITS: [[&str; 2]; 2] = [["ms", "ms"], ["token/s", "MiB"]];
const HEIGHT: f64 = 208.0;

#[derive(Clone, Debug, PartialEq)]
struct Measured {
    prompt: u32,
    batch: u32,
    cache: bool,
    first_ms: f64,
    last_ms: f64,
    gap_ms: f64,
    tps: f64,
    peak_mib: f64,
}

impl Measured {
    fn parse(v: &Value) -> Option<Self> {
        Some(Self {
            prompt: v["prompt"].as_u64()?.try_into().ok()?,
            batch: v["batch"].as_u64()?.try_into().ok()?,
            cache: v["cache"].as_bool()?,
            first_ms: v["first_ms"].as_f64()?,
            last_ms: v["last_ms"].as_f64()?,
            gap_ms: v["gap_ms"].as_f64()?,
            tps: v["tps"].as_f64()?,
            peak_mib: v["peak_mib"].as_f64()?,
        })
    }

    fn valid(&self) -> bool {
        self.first_ms > 0.0
            && self.first_ms <= self.last_ms
            && self.gap_ms >= 0.0
            && self.tps > 0.0
            && self.peak_mib > 0.0
    }

    fn values(&self, part: usize) -> [f64; 2] {
        if part == 0 {
            [self.first_ms, self.gap_ms]
        } else {
            [self.tps, self.peak_mib]
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Latency {
    rows: [[[Option<Measured>; 2]; 2]; 2],
    prompt: usize,
    batch: usize,
    cache: usize,
    shown: bool,
}

impl Latency {
    pub(super) fn new(params: &Value) -> Option<Self> {
        if params["generate"].as_u64()? != 32 {
            return None;
        }
        let mut rows: [[[Option<Measured>; 2]; 2]; 2] = Default::default();
        for entry in params["rows"].as_array()? {
            let Some(row) = Measured::parse(entry) else {
                continue;
            };
            let Some(prompt) = PROMPTS.iter().position(|&v| v == row.prompt) else {
                continue;
            };
            let Some(batch) = BATCHES.iter().position(|&v| v == row.batch) else {
                continue;
            };
            if row.valid() {
                let cache = usize::from(row.cache);
                let place = &mut rows[prompt][batch][cache];
                if place.is_some() {
                    return None;
                }
                *place = Some(row);
            }
        }
        Some(Self {
            rows,
            prompt: 0,
            batch: 0,
            cache: 0,
            shown: false,
        })
    }

    fn selected(&self) -> Option<&Measured> {
        self.rows[self.prompt][self.batch][self.cache].as_ref()
    }

    fn readout(&self, part: usize) -> Vec<Line> {
        let values = self.selected().map(|row| row.values(part));
        LABELS[part]
            .iter()
            .zip(UNITS[part])
            .enumerate()
            .map(|(i, (label, unit))| {
                let value =
                    values.map_or_else(|| "未量".into(), |v| format!("{} {unit}", num(v[i], 3)));
                line(label, value, Tone::Plain)
            })
            .collect()
    }
}

impl Panel for Latency {
    fn parts(&self) -> Vec<Part> {
        let pick = |key: &str, label: &str, options: [&str; 2], at| Knob::Pick {
            key: key.into(),
            label: label.into(),
            options: options.map(String::from).to_vec(),
            at,
        };
        let knobs = vec![
            pick("prompt", "輸入 token", ["16", "128"], self.prompt),
            pick("batch", "批次", ["1", "4"], self.batch),
            pick("cache", "KV 快取", ["關", "開"], self.cache),
            Knob::Press {
                key: "show".into(),
                label: "看測量".into(),
            },
        ];
        let lines = |part: usize| {
            if self.shown {
                self.readout(part)
            } else {
                LABELS[part]
                    .iter()
                    .map(|label| line(label, super::inference::BLANK, Tone::Plain))
                    .collect()
            }
        };
        vec![
            Part {
                knobs,
                lines: lines(0),
            },
            Part {
                knobs: vec![],
                lines: lines(1),
            },
        ]
    }

    fn height(&self, _part: usize, _w: f64) -> f64 {
        HEIGHT
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        if part >= LABELS.len() || w < 140.0 {
            return out;
        }
        if !self.shown {
            text(
                &mut out,
                "試選設定，再看實測數字",
                w / 2.0,
                HEIGHT / 2.0,
                c.c.muted,
                TextAlign::Center,
            );
            return out;
        }
        let heading = format!("輸入 {}：快取開關、批次並排比", PROMPTS[self.prompt]);
        text(&mut out, heading, 10.0, 14.0, c.c.muted, TextAlign::Left);
        for (i, (label, unit)) in LABELS[part].iter().zip(UNITS[part]).enumerate() {
            let top = 36.0 + i as f64 * 92.0;
            text(
                &mut out,
                format!("{label}（{unit}）"),
                10.0,
                top,
                c.c.fg,
                TextAlign::Left,
            );
            // 同一個指標兩種輸入長度用同一把尺，換長度看得出變化；首字和間隔也同一把
            let axis = self
                .rows
                .iter()
                .flatten()
                .flatten()
                .filter_map(Option::as_ref)
                .map(|row| {
                    let v = row.values(part);
                    if part == 0 {
                        v[0].max(v[1])
                    } else {
                        v[i]
                    }
                })
                .fold(0.0, f64::max);
            for (at, (batch, cache)) in [(0, 0), (0, 1), (1, 0), (1, 1)].into_iter().enumerate() {
                let value = self.rows[self.prompt][batch][cache]
                    .as_ref()
                    .map(|row| row.values(part)[i]);
                let now = (batch, cache) == (self.batch, self.cache);
                meter(
                    &mut out,
                    m,
                    w,
                    top + 18.0 + at as f64 * 16.0,
                    &format!("批次{}・{}", BATCHES[batch], ["關", "開"][cache]),
                    &value.map_or_else(|| "未量".into(), |v| num(v, 3)),
                    value.map_or(0.0, |v| v / axis),
                    (
                        if now { c.c.fg } else { c.c.muted },
                        [c.c.accent, c.z][cache],
                        if now { c.c.fg } else { c.c.muted },
                    ),
                    64.0,
                );
            }
        }
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        let idx = v.round().clamp(0.0, 1.0) as usize;
        match key {
            "prompt" => self.prompt = idx,
            "batch" => self.batch = idx,
            "cache" => self.cache = idx,
            "show" => {}
            _ => return,
        }
        self.shown = true;
    }

    fn save(&self) -> Value {
        json!({ "prompt": self.prompt, "batch": self.batch, "cache": self.cache, "shown": self.shown })
    }

    fn load(&mut self, v: &Value) {
        for key in ["prompt", "batch", "cache"] {
            if let Some(value) = v[key].as_u64() {
                self.set(key, value.min(1) as f64);
            }
        }
        self.shown = v["shown"].as_bool().unwrap_or(false);
    }

    fn seen(&self) -> Vec<String> {
        let mut out = vec![format!(
            "輸入 {} token、批次 {}、KV 快取{}、生成 32 token",
            PROMPTS[self.prompt],
            BATCHES[self.batch],
            ["關", "開"][self.cache]
        )];
        if self.shown {
            out.extend(
                (0..2)
                    .flat_map(|part| self.readout(part))
                    .map(|l| format!("{} {}", l.label, l.value)),
            );
            if let Some(row) = self.selected() {
                out.push(format!("末字時間 {} ms", num(row.last_ms, 3)));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measured_columns_are_used_unchanged_and_missing_rows_stay_empty() {
        let params = json!({"generate": 32, "rows": [{
            "prompt": 16, "batch": 1, "cache": false, "first_ms": 1.076,
            "last_ms": 32.967, "gap_ms": 1.029, "tps": 970.675, "peak_mib": 59.241
        }]});
        let mut result = Math::new("latency", &params).unwrap();
        assert_eq!(result.parts().len(), 2);
        assert!(result
            .parts()
            .iter()
            .flat_map(|p| &p.lines)
            .all(|l| l.value == "—"));
        assert_eq!(result.seen().len(), 1);
        super::super::tests::clean(&result, 2);
        result.set("show", 0.0);
        assert_eq!(result.parts()[0].lines[1].value, "1.029 ms");
        assert_eq!(result.parts()[1].lines[0].value, "970.675 token/s");
        super::super::tests::clean(&result, 2);
        result.set("cache", 1.0);
        assert!(result
            .parts()
            .iter()
            .flat_map(|p| &p.lines)
            .all(|l| l.value == "未量"));
        let mut reopened = Math::new("latency", &params).unwrap();
        reopened.load(&result.save());
        assert_eq!(reopened, result);
        super::super::tests::clean(&reopened, 2);
    }
}
