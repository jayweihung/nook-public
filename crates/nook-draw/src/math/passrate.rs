//! 會照題目做了嗎（sft-2）：同一個題目微調前後的詩並排、每條規則打勾打叉，和三組通過率。
//! 詩、過不過、通過率都照 `params` 給的，這裡不自己判。
//! `params.poems`：`[{"q":"題目","before":{"text":"…","pass":[四句,字數一樣,停得下來]},"after":{…}}]`；
//! `params.rates`：`{"before":r,"after":r,"nomask":r}`，r 是三條各自的比例 `[a,b,c]`，或一個數（三條全過）。
//! 沒給的那一塊畫示範資料，圖上寫明。
use super::*;

const POEM_H: f64 = 250.0;
const RATE_H: f64 = 178.0;
const PAD: f64 = 8.0;
/// 一首最多畫幾句、一句最多幾個字（模型沒停下來時會很長）
const ROWS: usize = 6;
const CHARS: usize = 10;
const MAX_POEMS: usize = 50;
const RULES: [&str; 3] = ["四句", "每句字數一樣", "停得下來"];
const SIDES: [&str; 2] = ["微調前", "微調後"];
const GROUPS: [&str; 3] = ["微調前", "微調後", "沒遮題目"];
const DEMO: &str = "示範資料，不是實測";

#[derive(Clone, Debug, PartialEq)]
struct Poem {
    q: String,
    sides: [(String, [bool; 3]); 2],
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Passrate {
    poems: Vec<Poem>,
    rates: [[f64; 3]; 3],
    /// 通過率是三條分開的（false＝只有三條全過的一個數）
    each: bool,
    demo_poems: bool,
    demo_rates: bool,
    at: usize,
    rule: usize,
}

fn poem(v: &Value) -> Option<Poem> {
    let side = |k: &str| {
        let text = v[k]["text"].as_str()?;
        let pass: [bool; 3] = serde_json::from_value(v[k]["pass"].clone()).ok()?;
        Some((text.chars().take(400).collect::<String>(), pass))
    };
    Some(Poem {
        q: v["q"].as_str()?.chars().take(20).collect(),
        sides: [side("before")?, side("after")?],
    })
}

/// (三組的比例、是不是三條分開)
fn rates(v: &Value) -> Option<([[f64; 3]; 3], bool)> {
    let ok = |r: f64| (0.0..=1.0).contains(&r);
    let mut out = [[0.0; 3]; 3];
    let mut each = None;
    for (i, k) in ["before", "after", "nomask"].iter().enumerate() {
        let (r, split) = match v[*k].as_f64() {
            Some(r) => ([r; 3], false),
            None => (serde_json::from_value(v[*k].clone()).ok()?, true),
        };
        if !r.iter().all(|&r| ok(r)) || each.is_some_and(|e| e != split) {
            return None;
        }
        (out[i], each) = (r, Some(split));
    }
    Some((out, each?))
}

fn demo() -> Vec<Poem> {
    let p = |q: &str, before: &str, b: [bool; 3], after: &str| Poem {
        q: q.into(),
        sides: [(before.into(), b), (after.into(), [true; 3])],
    };
    vec![
        p(
            "寫月亮",
            "月出東山上，照我窗前影。風來不知處，夜長人未眠，舉頭又低頭，一杯復一杯",
            [false, true, false],
            "明月照高樓，清光入水流。故人千里外，一夜共清秋。",
        ),
        p(
            "寫春天",
            "春風吹柳綠成行，燕子歸來。花落。",
            [false, false, true],
            "春來江水綠，雨過百花新。燕子銜泥去，青山正可人。",
        ),
    ]
}

impl Passrate {
    pub(super) fn new(params: &Value) -> Option<Passrate> {
        let (poems, demo_poems) = match &params["poems"] {
            Value::Null => (demo(), true),
            v => {
                let list = v.as_array()?;
                if list.is_empty() || list.len() > MAX_POEMS {
                    return None;
                }
                (list.iter().map(poem).collect::<Option<Vec<_>>>()?, false)
            }
        };
        let ((rates, each), demo_rates) = match &params["rates"] {
            Value::Null => (
                (
                    [[0.12, 0.3, 0.05], [0.93, 0.86, 0.97], [0.55, 0.48, 0.7]],
                    true,
                ),
                true,
            ),
            v => (rates(v)?, false),
        };
        Some(Passrate {
            poems,
            rates,
            each,
            demo_poems,
            demo_rates,
            at: 0,
            rule: 0,
        })
    }

    fn rule_name(&self) -> &'static str {
        if self.each {
            RULES[self.rule]
        } else {
            "三條全過"
        }
    }

    fn draw_poems(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let p = &self.poems[self.at];
        let said = format!("題目：{}　（{}／{}）", p.q, self.at + 1, self.poems.len());
        text(out, said, PAD, 16.0, c.c.fg, TextAlign::Left);
        let col = (w - PAD) / 2.0;
        for (i, (poem, pass)) in p.sides.iter().enumerate() {
            let x = PAD / 2.0 + i as f64 * col;
            frame(out, x, 26.0, col - 4.0, 198.0, c.c.line);
            let mid = x + col / 2.0 - 2.0;
            let color = [c.c.accent, c.z][i];
            text(out, SIDES[i], mid, 42.0, color, TextAlign::Center);
            let lines: Vec<&str> = poem
                .split(['，', '。', '！', '？', '；', '\n'])
                .filter(|s| !s.trim().is_empty())
                .collect();
            for (row, s) in lines.iter().take(ROWS).enumerate() {
                let mut shown: String = s.chars().take(CHARS).collect();
                if shown.len() < s.len() {
                    shown.push('…');
                }
                // 超過版面的最後一行改寫還有幾句
                if row == ROWS - 1 && lines.len() > ROWS {
                    shown = format!("…還有 {} 句", lines.len() - row);
                }
                let y = 62.0 + row as f64 * 17.0;
                text(out, shown, mid, y, c.c.fg, TextAlign::Center);
            }
            for (k, &ok) in pass.iter().enumerate() {
                let y = 172.0 + k as f64 * 18.0;
                let (a, color) = (x + 10.0, if ok { c.c.accent } else { c.x });
                if ok {
                    segment(out, (a, y), (a + 4.0, y + 4.0), color, 2.5, false);
                    segment(
                        out,
                        (a + 4.0, y + 4.0),
                        (a + 12.0, y - 5.0),
                        color,
                        2.5,
                        false,
                    );
                } else {
                    segment(
                        out,
                        (a + 1.0, y - 5.0),
                        (a + 11.0, y + 5.0),
                        color,
                        2.5,
                        false,
                    );
                    segment(
                        out,
                        (a + 11.0, y - 5.0),
                        (a + 1.0, y + 5.0),
                        color,
                        2.5,
                        false,
                    );
                }
                text(out, RULES[k], a + 18.0, y, c.c.fg, TextAlign::Left);
            }
        }
        if self.demo_poems {
            text(out, DEMO, w / 2.0, 238.0, c.c.muted, TextAlign::Center);
        }
    }

    fn draw_rates(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let said = format!("通過率：{}", self.rule_name());
        text(out, said, PAD, 16.0, c.c.fg, TextAlign::Left);
        let (left, width) = (76.0, w - 76.0 - 52.0);
        for (i, name) in GROUPS.iter().enumerate() {
            let y = 34.0 + i as f64 * 38.0;
            let r = self.rates[i][self.rule];
            text(out, *name, PAD, y + 12.0, c.c.fg, TextAlign::Left);
            frame(out, left, y, width, 24.0, c.c.line);
            fill(
                out,
                left,
                y,
                width * r,
                24.0,
                [c.c.accent, c.z, c.c.muted][i],
            );
            let said = format!("{}%", num(r * 100.0, 1));
            text(out, said, w - 4.0, y + 12.0, c.c.fg, TextAlign::Right);
        }
        if self.demo_rates {
            text(out, DEMO, w / 2.0, 162.0, c.c.muted, TextAlign::Center);
        }
    }
}

impl Panel for Passrate {
    fn parts(&self) -> Vec<Part> {
        let said = |ok: &[bool; 3]| format!("{} 條過、共 3 條", ok.iter().filter(|&&b| b).count());
        let p = &self.poems[self.at];
        let tone = |ok: &[bool; 3]| {
            if *ok == [true; 3] {
                Tone::Good
            } else {
                Tone::Bad
            }
        };
        let demo = |on: bool| on.then(|| line("資料", DEMO, Tone::Plain));
        let mut first: Vec<Line> = (0..2)
            .map(|i| line(SIDES[i], said(&p.sides[i].1), tone(&p.sides[i].1)))
            .collect();
        first.extend(demo(self.demo_poems));
        let mut second: Vec<Line> = (0..3)
            .map(|i| {
                let v = format!("{}%", num(self.rates[i][self.rule] * 100.0, 1));
                line(GROUPS[i], v, Tone::Plain)
            })
            .collect();
        second.extend(demo(self.demo_rates));
        let rules = if self.each {
            vec![Knob::Pick {
                key: "rule".into(),
                label: "看哪一條".into(),
                options: RULES.map(String::from).to_vec(),
                at: self.rule,
            }]
        } else {
            Vec::new()
        };
        vec![
            Part {
                knobs: vec![Knob::Press {
                    key: "next".into(),
                    label: "換一題".into(),
                }],
                lines: first,
            },
            Part {
                knobs: rules,
                lines: second,
            },
        ]
    }

    fn height(&self, part: usize, _w: f64) -> f64 {
        match part {
            0 => POEM_H,
            _ => RATE_H,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => self.draw_poems(w, c, &mut out),
            1 => self.draw_rates(w, c, &mut out),
            _ => {}
        }
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        if !v.is_finite() {
            return;
        }
        match key {
            "next" => self.at = (self.at + 1) % self.poems.len(),
            "rule" if self.each => self.rule = v.round().clamp(0.0, 2.0) as usize,
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"at": self.at, "rule": self.rule})
    }

    fn load(&mut self, v: &Value) {
        if let Some(at) = v["at"].as_u64() {
            self.at = (at as usize).min(self.poems.len() - 1);
        }
        if let Some(r) = v["rule"].as_f64() {
            self.set("rule", r);
        }
    }

    fn seen(&self) -> Vec<String> {
        let p = &self.poems[self.at];
        let failed = |ok: &[bool; 3]| {
            let bad: Vec<&str> = (0..3).filter(|&i| !ok[i]).map(|i| RULES[i]).collect();
            if bad.is_empty() {
                "三條都過".into()
            } else {
                format!("沒過：{}", bad.join("、"))
            }
        };
        let r = |i: usize| num(self.rates[i][self.rule] * 100.0, 1);
        vec![
            format!(
                "題目「{}」，微調前{}；微調後{}",
                p.q,
                failed(&p.sides[0].1),
                failed(&p.sides[1].1)
            ),
            format!(
                "{}的通過率：微調前 {}%、微調後 {}%、沒遮題目 {}%{}",
                self.rule_name(),
                r(0),
                r(1),
                r(2),
                if self.demo_rates {
                    "（示範資料）"
                } else {
                    ""
                }
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::clean;
    use super::*;

    #[test]
    fn demo_then_real_data() {
        let mut m = Math::new("passrate", &Value::Null).unwrap();
        clean(&m, 2);
        assert!(m.parts()[0].lines.iter().any(|l| l.value == DEMO));
        m.set("next", 0.0);
        m.set("next", 0.0);
        assert!(m.seen()[0].contains("寫月亮"));
        let p = json!({
            "poems": [{"q": "雨", "before": {"text": "雨。".repeat(100), "pass": [false, true, false]},
                        "after": {"text": "一二三四五六七八九十一二三，好。", "pass": [true, false, true]}}],
            "rates": {"before": 0.1, "after": 0.9, "nomask": 0.4}
        });
        let mut m = Math::new("passrate", &p).unwrap();
        clean(&m, 2);
        assert!(m.parts()[0].lines.iter().all(|l| l.value != DEMO));
        assert!(m.parts()[1].knobs.is_empty(), "只有一個數就不能挑規則");
        assert!(m.seen()[1].starts_with("三條全過的通過率：微調前 10%"));
        let half = json!({"rates": {"before": 0.945, "after": 0.995, "nomask": 0.965}});
        let said = Math::new("passrate", &half).unwrap().seen()[1].clone();
        assert!(said.contains("94.5%") && said.contains("99.5%"), "{said}");
        m.load(&json!({"at": 99, "rule": 2}));
        assert!(m.seen()[0].contains("雨"));
    }

    #[test]
    fn junk_params() {
        for p in [
            json!({"poems": []}),
            json!({"poems": [{"q": "雨"}]}),
            json!({"rates": {"before": 1.5, "after": 0.9, "nomask": 0.4}}),
            json!({"rates": {"before": 0.5, "after": [0.9, 0.9, 0.9], "nomask": 0.4}}),
            json!({"rates": {"before": 0.5}}),
        ] {
            assert!(Math::new("passrate", &p).is_none(), "{p}");
        }
    }
}
