//! 一層一層做出來（#1452，課 chip-process-01）：反相器的剖面圖分 14 步長出來，左 NMOS、右 PMOS。
//! 幾何只有一份（橫向是寬度的比例、縱向是矽表面起算的 µm），「平常」和「照真的比例」只差高度怎麼換算。
//! 金屬、多晶矽、li 的厚度和高度出自 SkyWater SKY130 PDK「Process Stack Diagram」（Apache 2.0）：
//! https://skywater-pdk.readthedocs.io/en/main/rules/assumptions.html 。圖裡的閘極在通道上，貼著矽表面。
use super::inference::{index, press, saved, seen};
use super::*;

const STEPS: [(&str, &str, &str); 14] = [
    (
        "晶圓",
        "一片很純的矽，先摻一點硼，變成 P 型",
        "電晶體要從同一種底開始",
    ),
    (
        "隔離溝",
        "在兩顆電晶體中間挖溝，填滿氧化矽，再磨平",
        "讓旁邊的電晶體不會互相漏電",
    ),
    (
        "井和調門檻",
        "右邊打進磷變成 N 井，左邊補一點硼；兩邊表面再各打一點點雜質",
        "PMOS 要站在 N 型的底上；表面那一點點決定幾伏才打開",
    ),
    (
        "閘極氧化層",
        "整片長一層很薄的氧化矽",
        "閘極要隔著它控制下面，不能碰到",
    ),
    (
        "多晶矽",
        "整片蓋一層多晶矽，曝光，只留下兩條閘極",
        "這兩條線的寬度就是電晶體的長度，尺寸管得最嚴",
    ),
    (
        "淺摻雜和側壁",
        "閘極兩邊先打淺淺的一層，再長出側壁",
        "讓汲極旁邊的電場小一點，電晶體才不會慢慢壞掉",
    ),
    (
        "源極和汲極",
        "左邊打 N 型、右邊打 P 型，很濃",
        "打 N 和打 P 各要一張光罩；閘極和側壁自己擋住底下，靠閘極的那個邊不用再對準",
    ),
    (
        "退火",
        "很快加熱一下再冷卻",
        "把打亂的矽排回去，摻進去的原子才有作用",
    ),
    (
        "矽化物",
        "矽和多晶矽的表面變成金屬化合物",
        "接觸的電阻才會小",
    ),
    (
        "第一層絕緣和接觸孔",
        "蓋氧化矽、磨平、挖洞、填金屬",
        "把下面的電晶體接上來",
    ),
    (
        "局部連線（li）",
        "很薄的一層氮化鈦",
        "只接旁邊的東西，電阻大，不走遠",
    ),
    (
        "第一層金屬",
        "蓋絕緣層、磨平、打孔填滿，再蓋鋁、曝光、挖掉不要的",
        "接出 VDD、GND、輸入、輸出",
    ),
    (
        "金屬 2 到 5",
        "絕緣、磨平、打孔、蓋鋁、挖，整套再做四次，越上面越厚",
        "厚的電阻小，拿來走電源和遠路",
    ),
    (
        "保護層",
        "最上面蓋一層，只在接腳開窗",
        "擋水氣和刮傷，開窗的地方才接得到外面",
    ),
];

/// 材料：名字、顏色（每一步都一樣）
const MATERIALS: [(&str, u32); 16] = [
    ("P 型矽", 0x8a8f98),
    ("N 井", 0xb9a86a),
    ("氧化矽", 0x7fb2d9),
    ("多晶矽", 0xd9667a),
    ("N 淺摻雜", 0xf0b27a),
    ("P 淺摻雜", 0xc3a6e6),
    ("N 濃摻雜", 0xe0751f),
    ("P 濃摻雜", 0x8a56c9),
    ("側壁", 0x3f9d8f),
    ("矽化物", 0xf2d13d),
    ("鎢", 0x5a6070),
    ("氮化鈦", 0x8fce6a),
    ("鋁", 0xb8c4d0),
    ("保護層", 0x9c7a5b),
    ("P 井", 0x8c7fa8),
    ("調門檻雜質", 0xd98fc0),
];
const P_SI: usize = 0;
const N_WELL: usize = 1;
const OXIDE: usize = 2;
const POLY: usize = 3;
const N_LIGHT: usize = 4;
const P_LIGHT: usize = 5;
const N_HEAVY: usize = 6;
const P_HEAVY: usize = 7;
const SPACER: usize = 8;
const SILICIDE: usize = 9;
const PLUG: usize = 10;
const TIN: usize = 11;
const METAL: usize = 12;
const COVER: usize = 13;
const P_WELL: usize = 14;
const ADJUST: usize = 15;

/// 每一步的高度（下, 上），µm
const MET: [(f64, f64); 5] = [
    (1.3761, 1.7361),
    (2.0061, 2.3661),
    (2.7861, 3.6311),
    (4.0211, 4.8661),
    (5.3711, 6.6311),
];
const LI: (f64, f64) = (0.9361, 1.0361);
const TOP: f64 = 7.0;
const DEEP: f64 = -1.2;

struct Block {
    material: usize,
    /// 第幾步長出來
    step: usize,
    /// 第幾步起拿掉
    gone: usize,
    x: (f64, f64),
    y: (f64, f64),
    thick: &'static str,
    /// 墊在後面的絕緣，別的東西畫在它上面
    back: bool,
}

fn block(material: usize, step: usize, x: (f64, f64), y: (f64, f64)) -> Block {
    Block {
        material,
        step,
        gone: usize::MAX,
        x,
        y,
        thick: "",
        back: false,
    }
}

/// 全部的材料塊，照畫的順序
fn blocks() -> Vec<Block> {
    let back = |material, step, x, y| Block {
        back: true,
        ..block(material, step, x, y)
    };
    let mut out = vec![
        block(P_SI, 1, (0.0, 1.0), (DEEP, 0.0)),
        block(N_WELL, 3, (0.5, 1.0), (-0.9, 0.0)),
        block(P_WELL, 3, (0.0, 0.5), (-0.9, 0.0)),
        block(ADJUST, 3, (0.0, 0.46), (-0.025, 0.0)),
        block(ADJUST, 3, (0.54, 1.0), (-0.025, 0.0)),
        block(OXIDE, 2, (0.46, 0.54), (-0.4, 0.0)),
        Block {
            gone: 9,
            ..block(OXIDE, 4, (0.0, 1.0), (0.0, 0.03))
        },
    ];
    // 兩顆電晶體：閘極左緣、淺摻雜、濃摻雜
    for (gate, light, heavy) in [(0.20, N_LIGHT, N_HEAVY), (0.72, P_LIGHT, P_HEAVY)] {
        let (left, right) = (gate - 0.12, gate + 0.20);
        out.push(block(light, 6, (left, gate), (-0.08, 0.0)));
        out.push(block(light, 6, (gate + 0.08, right), (-0.08, 0.0)));
        for x in [(left, gate - 0.025), (gate + 0.105, right)] {
            out.push(block(heavy, 7, x, (-0.2, 0.0)));
            out.push(block(SILICIDE, 9, x, (-0.03, 0.0)));
        }
        out.push(block(OXIDE, 4, (gate - 0.025, gate + 0.105), (0.0, 0.03)));
        out.push(Block {
            thick: "0.18 µm",
            ..block(POLY, 5, (gate, gate + 0.08), (0.0, 0.18))
        });
        out.push(block(SPACER, 6, (gate - 0.025, gate), (0.0, 0.18)));
        out.push(block(SPACER, 6, (gate + 0.08, gate + 0.105), (0.0, 0.18)));
        out.push(block(SILICIDE, 9, (gate, gate + 0.08), (0.15, 0.18)));
    }
    // 接觸孔和 li
    out.push(back(OXIDE, 10, (0.0, 1.0), (0.0, LI.0)));
    for x in [0.11, 0.33, 0.63, 0.85] {
        out.push(block(PLUG, 10, (x, x + 0.04), (0.0, LI.0)));
    }
    out.push(back(OXIDE, 11, (0.0, 1.0), (LI.0, LI.1)));
    for x in [(0.09, 0.17), (0.31, 0.69), (0.83, 0.91)] {
        out.push(Block {
            thick: "0.1 µm",
            ..block(TIN, 11, x, LI)
        });
    }
    // 五層金屬：(下面的孔, 金屬線)
    type Level = ([f64; 3], f64, [(f64, f64); 3], &'static str);
    let levels: [Level; 5] = [
        (
            [0.11, 0.48, 0.85],
            0.04,
            [(0.05, 0.22), (0.40, 0.60), (0.78, 0.95)],
            "0.36 µm",
        ),
        (
            [0.12, 0.48, 0.84],
            0.04,
            [(0.04, 0.26), (0.36, 0.64), (0.74, 0.96)],
            "0.36 µm",
        ),
        (
            [0.20, 0.48, 0.76],
            0.04,
            [(0.04, 0.28), (0.34, 0.66), (0.72, 0.96)],
            "0.845 µm",
        ),
        (
            [0.18, 0.50, 0.76],
            0.05,
            [(0.10, 0.30), (0.44, 0.66), (0.74, 0.94)],
            "0.845 µm",
        ),
        (
            [0.19, 0.50, 0.80],
            0.06,
            [(0.06, 0.28), (0.40, 0.72), (0.76, 0.96)],
            "1.26 µm",
        ),
    ];
    let mut under = LI.1;
    for (i, (plugs, wide, lines, thick)) in levels.into_iter().enumerate() {
        let step = if i == 0 { 12 } else { 13 };
        let (low, high) = MET[i];
        // 最上層的金屬泡在保護層裡
        out.push(back(
            OXIDE,
            step,
            (0.0, 1.0),
            (under, if i == 4 { low } else { high }),
        ));
        for x in plugs {
            out.push(block(PLUG, step, (x, x + wide), (under, low)));
        }
        for x in lines {
            out.push(Block {
                thick,
                ..block(METAL, step, x, (low, high))
            });
        }
        under = high;
    }
    // 保護層，中間那塊金屬上面開窗
    let (low, high) = MET[4];
    out.push(back(COVER, 14, (0.0, 1.0), (low, high)));
    out.push(back(COVER, 14, (0.0, 0.44), (high, TOP)));
    out.push(back(COVER, 14, (0.68, 1.0), (high, TOP)));
    out
}

const HEAD: f64 = 12.0;
/// 圖的上緣、下緣
const UP: f64 = 30.0;
const DOWN: f64 = 342.0;
const SIDES: f64 = 356.0;
const LEGEND: f64 = 378.0;
const ROW: f64 = 20.0;
const COLUMN: f64 = 96.0;
const SIDE: f64 = 10.0;

/// 「平常」的高度：(µm, 畫面的 y)，中間照比例內插
const LOOSE: [(f64, f64); 17] = [
    (DEEP, DOWN),
    (-0.4, 318.0),
    (0.0, 282.0),
    (0.18, 264.0),
    (0.9361, 228.0),
    (1.0361, 218.0),
    (1.3761, 208.0),
    (1.7361, 194.0),
    (2.0061, 184.0),
    (2.3661, 172.0),
    (2.7861, 160.0),
    (3.6311, 136.0),
    (4.0211, 124.0),
    (4.8661, 98.0),
    (5.3711, 84.0),
    (6.6311, 48.0),
    (TOP, UP),
];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Process {
    step: usize,
    scale: bool,
    /// 點到的材料和厚度
    picked: Option<(usize, &'static str)>,
}

impl Process {
    pub(super) fn new(params: &Value) -> Self {
        let step = params["step"]
            .as_f64()
            .filter(|v| v.is_finite())
            .unwrap_or(1.0);
        Self {
            step: step.round().clamp(1.0, 14.0) as usize,
            scale: params["scale"].as_bool().unwrap_or(false),
            picked: None,
        }
    }

    fn go(&mut self, step: usize) {
        let step = step.clamp(1, STEPS.len());
        if step != self.step {
            self.step = step;
            self.picked = None;
        }
    }

    /// 照真的比例時左邊留給尺
    fn left(&self) -> f64 {
        if self.scale {
            34.0
        } else {
            SIDE
        }
    }

    fn y(&self, um: f64) -> f64 {
        if self.scale {
            // 矽表面以上照比例；基板只是墊著
            let base = DOWN - 32.0;
            return if um >= 0.0 {
                base - um / TOP * (base - UP)
            } else {
                base + um / DEEP * (DOWN - base)
            };
        }
        let i = LOOSE
            .iter()
            .position(|p| um <= p.0)
            .unwrap_or(LOOSE.len() - 1)
            .max(1);
        let ((a, ya), (b, yb)) = (LOOSE[i - 1], LOOSE[i]);
        ya + (um - a) / (b - a) * (yb - ya)
    }

    /// 這一步看得到的塊，照畫的順序（墊底的絕緣先畫）
    fn shown(&self) -> Vec<Block> {
        let mut out: Vec<Block> = blocks()
            .into_iter()
            .filter(|b| b.step <= self.step && self.step < b.gone)
            .collect();
        out.sort_by_key(|b| !b.back);
        out
    }

    /// 這一步動到的：新長出來的；退火沒有新東西，是打過雜質的地方
    fn touched(&self, b: &Block) -> bool {
        if self.step == 8 {
            matches!(
                b.material,
                N_WELL | P_WELL | ADJUST | N_LIGHT | P_LIGHT | N_HEAVY | P_HEAVY
            )
        } else {
            b.step == self.step
        }
    }

    fn area(&self, b: &Block, w: f64) -> (f64, f64, f64, f64) {
        let wide = w - self.left() - SIDE;
        let x = self.left() + wide * b.x.0;
        let (top, bottom) = (self.y(b.y.1), self.y(b.y.0));
        (x, top, wide * (b.x.1 - b.x.0), (bottom - top).max(1.0))
    }

    fn legend(&self) -> Vec<usize> {
        let shown = self.shown();
        (0..MATERIALS.len())
            .filter(|m| shown.iter().any(|b| b.material == *m))
            .collect()
    }

    fn columns(w: f64) -> usize {
        (((w - 2.0 * SIDE) / COLUMN) as usize).max(1)
    }

    fn lines(&self) -> Vec<Line> {
        let (name, what, why) = STEPS[self.step - 1];
        let mut out = vec![
            line(
                "步驟",
                format!("{}／{} {name}", self.step, STEPS.len()),
                Tone::Plain,
            ),
            line("做什麼", what, Tone::Plain),
            line("為什麼", why, Tone::Plain),
        ];
        if let Some((material, thick)) = self.picked {
            let mut say = MATERIALS[material].0.to_string();
            if !thick.is_empty() {
                say = format!("{say}，厚 {thick}");
            }
            out.push(line("點到的", say, Tone::Good));
        }
        out
    }
}

impl Panel for Process {
    fn parts(&self) -> Vec<Part> {
        vec![Part {
            knobs: vec![
                press("prev", "上一步"),
                press("next", "下一步"),
                Knob::Slide {
                    key: "step".into(),
                    label: "步驟".into(),
                    lo: 1.0,
                    hi: STEPS.len() as f64,
                    step: 1.0,
                    v: self.step as f64,
                    text: STEPS[self.step - 1].0.into(),
                },
                Knob::Pick {
                    key: "scale".into(),
                    label: "高度".into(),
                    options: vec!["平常".into(), "照真的比例".into()],
                    at: usize::from(self.scale),
                },
            ],
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, w: f64) -> f64 {
        LEGEND + self.legend().len().div_ceil(Self::columns(w)) as f64 * ROW
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let color = |m: usize| mix(MATERIALS[m].1, c.c.bg, 0.15);
        text(
            &mut out,
            format!("第 {}／{} 步", self.step, STEPS.len()),
            SIDE,
            HEAD,
            c.c.fg,
            TextAlign::Left,
        );
        let note = if self.scale {
            "尺：µm（基板沒照比例）"
        } else {
            "高度沒有照比例"
        };
        text(&mut out, note, w - SIDE, HEAD, c.c.muted, TextAlign::Right);
        let shown = self.shown();
        for b in &shown {
            let (x, y, wide, high) = self.area(b, w);
            let fade = if self.touched(b) { 0.0 } else { 0.3 };
            fill(
                &mut out,
                x,
                y,
                wide,
                high,
                mix(color(b.material), c.c.bg, fade),
            );
        }
        for b in shown.iter().filter(|b| self.touched(b)) {
            let (x, y, wide, high) = self.area(b, w);
            frame_w(&mut out, x, y, wide, high, c.c.accent, 2.0);
        }
        if self.scale {
            let at = self.left() - 6.0;
            segment(
                &mut out,
                (at, self.y(0.0)),
                (at, self.y(TOP)),
                c.c.muted,
                1.0,
                false,
            );
            for um in 0..=7 {
                let y = self.y(f64::from(um));
                segment(&mut out, (at - 4.0, y), (at, y), c.c.muted, 1.0, false);
                text(
                    &mut out,
                    um.to_string(),
                    at - 7.0,
                    y,
                    c.c.muted,
                    TextAlign::Right,
                );
            }
        }
        let wide = w - self.left() - SIDE;
        let at = |share: f64| self.left() + wide * share;
        if self.step == 12 {
            let above = self.y(MET[0].1) - 10.0;
            for (name, x) in [("GND", 0.135), ("輸出", 0.50), ("VDD", 0.865)] {
                text(&mut out, name, at(x), above, c.c.fg, TextAlign::Center);
            }
        }
        for (name, x) in [("NMOS", 0.24), ("PMOS", 0.76)] {
            text(&mut out, name, at(x), SIDES, c.c.fg, TextAlign::Center);
        }
        let columns = Self::columns(w);
        for (i, m) in self.legend().into_iter().enumerate() {
            let x = SIDE + (i % columns) as f64 * COLUMN;
            let y = LEGEND + (i / columns) as f64 * ROW + 8.0;
            fill(&mut out, x, y - 6.0, 12.0, 12.0, color(m));
            text(
                &mut out,
                MATERIALS[m].0,
                x + 17.0,
                y,
                c.c.fg,
                TextAlign::Left,
            );
        }
        out
    }

    fn tap(&mut self, _: usize, w: f64, x: f64, y: f64) {
        // 很薄的塊至少給 10 的高度好點
        self.picked = self.shown().iter().rev().find_map(|b| {
            let (left, top, wide, high) = self.area(b, w);
            let grow = (10.0 - high).max(0.0) / 2.0;
            let inside = x >= left && x <= left + wide && y >= top - grow && y <= top + high + grow;
            inside.then_some((b.material, b.thick))
        });
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "prev" => self.go(self.step - 1),
            "next" => self.go(self.step + 1),
            "step" => self.go(index(v, STEPS.len())),
            "scale" => self.scale = index(v, 1) == 1,
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"step": self.step, "scale": usize::from(self.scale)})
    }

    fn load(&mut self, v: &Value) {
        self.go(saved(v, "step", self.step, STEPS.len()));
        self.scale = saved(v, "scale", usize::from(self.scale), 1) == 1;
    }

    fn seen(&self) -> Vec<String> {
        seen(
            format!(
                "第 {} 步{}",
                self.step,
                if self.scale { "，照真的比例" } else { "" }
            ),
            self.parts(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    // mutation：上一步下一步走過頭、超出的 step 沒夾住、重開回不到原本那步 → 紅
    #[test]
    fn 步驟夾在_1_到_14_撥過記得住() {
        assert_eq!(Process::new(&json!({"step": 99})).step, 14);
        assert_eq!(Process::new(&json!({"step": -3})).step, 1);
        let mut m = Math::new("process", &json!({})).unwrap();
        m.set("prev", 0.0);
        assert_eq!(m.parts()[0].lines[0].value, "1／14 晶圓");
        for _ in 0..20 {
            m.set("next", 0.0);
        }
        assert_eq!(m.parts()[0].lines[0].value, "14／14 保護層");
        m.set("scale", 1.0);
        super::super::tests::clean(&m, 1);
        let mut again = Math::new("process", &json!({})).unwrap();
        again.load(&m.save());
        assert_eq!(again, m);
    }

    // mutation：照真的比例高度寫錯、電晶體沒有佔在最底下 → 紅
    #[test]
    fn 照真的比例時高度跟_sky130_一樣() {
        let p = Process::new(&json!({"step": 14, "scale": true}));
        let px = |um: f64| p.y(0.0) - p.y(um);
        for (low, high) in MET {
            assert!((px(high) - px(low) - (high - low) * px(1.0)).abs() < 1e-9);
        }
        assert!(px(0.18) < 0.03 * px(TOP));
        assert_eq!(p.shown().iter().filter(|b| b.material == METAL).count(), 15);
    }

    // mutation：圖例列了看不到的材料、點塊沒反應、厚度掛錯 → 紅
    #[test]
    fn 圖例只列看得到的_點得到名字和厚度() {
        let mut p = Process::new(&json!({"step": 5}));
        assert_eq!(p.legend(), [P_SI, N_WELL, OXIDE, POLY, P_WELL, ADJUST]);
        let at = |p: &mut Process, x: f64, um: f64| {
            let w = 328.0;
            let px = p.left() + (w - p.left() - SIDE) * x;
            p.tap(0, w, px, p.y(um));
            p.lines().last().unwrap().value.clone()
        };
        assert_eq!(at(&mut p, 0.24, 0.1), "多晶矽，厚 0.18 µm");
        assert_eq!(at(&mut p, 0.24, -0.6), "P 井");
        assert_eq!(at(&mut p, 0.24, -1.1), "P 型矽");
        p.set("step", 14.0);
        assert_eq!(p.lines().len(), 3);
        assert_eq!(at(&mut p, 0.5, 6.0), "鋁，厚 1.26 µm");
        assert_eq!(at(&mut p, 0.9, 6.8), "保護層");
        assert!(!p.legend().contains(&99));
    }

    // mutation：窄螢幕字出界或疊在一起 → 紅
    #[test]
    fn 字在畫面裡_不互相疊() {
        for step in 1..=14 {
            for scale in [false, true] {
                let p = Process::new(&json!({"step": step, "scale": scale}));
                for w in [328.0, 800.0] {
                    let out = p.prims(0, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                    let areas: Vec<_> = (out.iter())
                        .filter_map(|x| match x {
                            Prim::Text {
                                text, x, y, align, ..
                            } => {
                                let wide: f64 = (text.chars())
                                    .map(|c| if c.is_ascii() { 0.6 } else { 1.0 })
                                    .sum::<f64>()
                                    * FONT;
                                let l = match align {
                                    TextAlign::Center => x - wide / 2.0,
                                    TextAlign::Right => x - wide,
                                    _ => *x,
                                };
                                Some((text, l, l + wide, y - FONT / 2.0, y + FONT / 2.0))
                            }
                            _ => None,
                        })
                        .collect();
                    for (i, a) in areas.iter().enumerate() {
                        let inside = a.1 >= 0.0 && a.2 <= w && a.3 >= 0.0 && a.4 <= p.height(0, w);
                        assert!(inside, "{step} {w} {} 出界", a.0);
                        for o in &areas[i + 1..] {
                            let hit = a.1 < o.2 && o.1 < a.2 && a.3 < o.4 && o.3 < a.4;
                            assert!(!hit, "{step} {scale} {w} {} 疊到 {}", a.0, o.0);
                        }
                    }
                }
            }
        }
    }
}
