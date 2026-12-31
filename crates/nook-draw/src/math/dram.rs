//! 換一種讀的順序（#1452，課 chip-dram-01）：同樣讀 1 KB，順序不同差十幾倍。DDR4-2666、16 位元、
//! 8 個 bank 分兩組：64 筆照順序排，
//! 換 bank 可以把關列、開列的時間疊起來，可是同組連讀、開列都有最小間隔，30 ns 裡最多開 4 列。
//! 間隔照 Samsung K4A8G165WC Rev. 1.5 第 60、61 頁，都進位到整數個時脈（0.75 ns）。
use super::inference::{index, saved, seen};
use super::*;

const BANKS: [u32; 4] = [1, 2, 4, 8];
const TRCD: f64 = 14.25;
const TCL: f64 = 14.25;
const TRP: f64 = 14.25;
const TRAS: f64 = 32.0;
/// 一筆資料佔資料線多久
const BURST: f64 = 3.0;
/// 兩個讀指令（不同組, 同組）
const CCD: (f64, f64) = (3.0, 5.25);
/// 兩次開列（不同組, 同組）
const RRD: (f64, f64) = (6.0, 6.75);
/// 這麼長的時間裡最多開 4 列
const FAW: f64 = 30.0;
const READS: usize = 64;
const BYTES: f64 = 16.0;
/// 時間圖看得到多長
const WINDOW: f64 = 200.0;

const SIDE: f64 = 10.0;
const LEFT: f64 = 60.0;
const LANE: f64 = 22.0;
const FIRST: f64 = 28.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Step {
    Close,
    Open,
    Wait,
    Data,
}

struct Span {
    bank: usize,
    kind: Step,
    from: f64,
    to: f64,
    /// 這一段屬於哪一列
    row: usize,
}

struct Run {
    spans: Vec<Span>,
    /// 總共多久
    time: f64,
    /// 有沒有讀指令在等同組的間隔
    same_group: bool,
    /// 有沒有開列在等「30 ns 最多 4 列」
    four: bool,
}

/// 第幾條 bank 在哪一組：輪流的時候先換組
fn group(lane: usize) -> usize {
    lane % 2
}

/// 全部走完
fn run(row_mode: bool, banks: u32) -> Run {
    let banks = banks as usize;
    let gap = |same: bool, (other, own): (f64, f64)| if same { own } else { other };
    // (開著的列, 什麼時候開的)
    let mut state = vec![(None::<usize>, 0.0f64); banks];
    let (mut acts, mut cmds) = (Vec::<(f64, usize)>::new(), Vec::<(f64, usize)>::new());
    let mut out = Run {
        spans: vec![],
        time: 0.0,
        same_group: false,
        four: false,
    };
    for n in 0..READS {
        let bank = n % banks;
        let row = if row_mode { 0 } else { n };
        let (open, mut opened) = state[bank];
        let g = group(bank);
        let mut push = |kind, from: f64, to: f64, row| {
            out.spans.push(Span {
                bank,
                kind,
                from,
                to,
                row,
            })
        };
        if open != Some(row) {
            let mut at = match open {
                Some(old) => {
                    push(Step::Close, opened + TRAS, opened + TRAS + TRP, old);
                    opened + TRAS + TRP
                }
                None => 0.0,
            };
            for &(a, other) in &acts {
                at = at.max(a + gap(other == g, RRD));
            }
            if acts.len() >= 4 {
                let free = acts[acts.len() - 4].0 + FAW;
                out.four |= free > at;
                at = at.max(free);
            }
            opened = at;
            acts.push((at, g));
            push(Step::Open, at, at + TRCD, row);
        }
        let mut cmd = (opened + TRCD).max(out.time - TCL);
        for &(a, other) in &cmds {
            let free = a + gap(other == g, CCD);
            out.same_group |= other == g && free > cmd;
            cmd = cmd.max(free);
        }
        cmds.push((cmd, g));
        push(Step::Wait, cmd, cmd + TCL, row);
        push(Step::Data, cmd + TCL, cmd + TCL + BURST, row);
        out.time = cmd + TCL + BURST;
        state[bank] = (Some(row), opened);
    }
    out
}

struct Sum {
    time: f64,
    rate: f64,
    /// 資料線用到幾成（%）
    used: f64,
}

fn sum(row_mode: bool, banks: u32) -> Sum {
    let time = run(row_mode, banks).time;
    Sum {
        time,
        rate: READS as f64 * BYTES / time,
        used: READS as f64 * BURST / time * 100.0,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Dram {
    /// true＝同一列一直讀
    row: bool,
    banks: usize,
    /// 時間圖左緣（ns）
    pos: f64,
    /// 上一次的 (row, banks)
    last: Option<(bool, usize)>,
}

impl Dram {
    pub(super) fn new(params: &Value) -> Self {
        let banks = params["banks"].as_u64().unwrap_or(1);
        Self {
            row: params["mode"].as_str() != Some("bank"),
            banks: BANKS
                .iter()
                .rposition(|b| u64::from(*b) <= banks)
                .unwrap_or(0),
            pos: 0.0,
            last: None,
        }
    }

    fn banks(&self) -> u32 {
        BANKS[self.chosen()]
    }

    /// 同一列一直讀只有 1、2 個 bank 可選
    fn chosen(&self) -> usize {
        if self.row {
            self.banks.min(1)
        } else {
            self.banks
        }
    }

    /// 現在卡在哪
    fn stuck(&self) -> &'static str {
        let now = run(self.row, self.banks());
        if now.four {
            "30 ns 裡已經開了 4 列，要等"
        } else if !self.row {
            "在等關列、開列"
        } else if now.same_group {
            "同一塊連著讀，每筆要隔 5.25 ns"
        } else {
            "兩組輪著讀，資料一筆接一筆，只有開頭在等開列"
        }
    }

    /// 時間圖最右能拉到哪
    fn most(&self) -> f64 {
        ((run(self.row, self.banks()).time - WINDOW) / 5.0)
            .ceil()
            .max(0.0)
            * 5.0
    }

    fn pick(&mut self, row: bool, banks: usize) {
        let was = (self.row, self.chosen());
        (self.row, self.banks) = (row, banks);
        if (self.row, self.chosen()) != was {
            self.last = Some(was);
            self.pos = 0.0;
        }
    }

    fn name(row: bool, banks: usize) -> String {
        let how = if row {
            "同一列一直讀"
        } else {
            "每筆換一列"
        };
        format!("{how}、{} 個 bank", BANKS[banks])
    }

    fn lines(&self) -> Vec<Line> {
        let now = sum(self.row, self.banks());
        let mut out = vec![
            line("花多久", format!("{:.2} ns", now.time), Tone::Plain),
            line("每秒", format!("{:.2} GB/s", now.rate), Tone::Plain),
            line("資料線用到", format!("{:.0}%", now.used), Tone::Plain),
            line("卡在哪", self.stuck(), Tone::Plain),
        ];
        if let Some((row, banks)) = self.last {
            let was = sum(row, BANKS[banks]);
            out.push(line(
                "上一次",
                format!(
                    "{}：{:.2} ns、{:.2} GB/s、{:.0}%",
                    Self::name(row, banks),
                    was.time,
                    was.rate,
                    was.used
                ),
                Tone::Plain,
            ));
        }
        out
    }

    /// 時間圖正中間那一刻，最後動到的 bank 和它開著的列
    fn now(&self, spans: &[Span]) -> (usize, Option<usize>) {
        let at = self.pos + WINDOW / 2.0;
        let bank = spans
            .iter()
            .filter(|s| s.kind != Step::Wait && s.from <= at)
            .max_by(|a, b| a.from.total_cmp(&b.from))
            .map_or(0, |s| s.bank);
        let last = spans
            .iter()
            .filter(|s| s.bank == bank && s.from <= at)
            .max_by(|a, b| a.from.total_cmp(&b.from));
        let open = last.filter(|s| s.kind != Step::Close).map(|s| s.row);
        (bank, open)
    }

    fn axis(&self) -> f64 {
        FIRST + LANE * f64::from(self.banks() + 1)
    }
}

impl Panel for Dram {
    fn parts(&self) -> Vec<Part> {
        let mut knobs = vec![Knob::Pick {
            key: "mode".into(),
            label: "怎麼讀".into(),
            options: vec!["同一列一直讀".into(), "每筆換一列".into()],
            at: usize::from(!self.row),
        }];
        let choices = if self.row { 2 } else { BANKS.len() };
        knobs.push(Knob::Pick {
            key: "banks".into(),
            label: "bank 數".into(),
            options: BANKS[..choices].iter().map(u32::to_string).collect(),
            at: self.chosen(),
        });
        knobs.push(Knob::Slide {
            key: "pos".into(),
            label: "往右看".into(),
            lo: 0.0,
            hi: self.most(),
            step: 5.0,
            v: self.pos,
            text: format!("{:.0}–{:.0} ns", self.pos, self.pos + WINDOW),
        });
        vec![Part {
            knobs,
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, _: f64) -> f64 {
        self.axis() + 150.0
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let color = |k: Step| match k {
            Step::Close => c.x,
            Step::Open => c.z,
            Step::Wait => mix(c.c.bg, c.c.muted, 0.45),
            Step::Data => c.c.accent,
        };
        for (i, (kind, name)) in [
            (Step::Close, "關"),
            (Step::Open, "開"),
            (Step::Wait, "等資料"),
            (Step::Data, "資料"),
        ]
        .into_iter()
        .enumerate()
        {
            let x = SIDE + i as f64 * 70.0;
            fill(&mut out, x, 7.0, 12.0, 12.0, color(kind));
            text(&mut out, name, x + 16.0, 13.0, c.c.fg, TextAlign::Left);
        }
        let banks = self.banks() as usize;
        let axis = self.axis();
        let x = |t: f64| LEFT + (w - LEFT - SIDE) * (t - self.pos) / WINDOW;
        for i in 0..=banks {
            let y = FIRST + i as f64 * LANE;
            let name = if i == 0 {
                "資料線".to_string()
            } else {
                format!("b{} 組{}", i - 1, group(i - 1) + 1)
            };
            text(&mut out, name, SIDE, y + 10.0, c.c.fg, TextAlign::Left);
            fill(
                &mut out,
                LEFT,
                y + 1.0,
                w - LEFT - SIDE,
                18.0,
                mix(c.c.bg, c.c.line, 0.35),
            );
        }
        let spans = run(self.row, self.banks()).spans;
        let mut block = |lane: usize, s: &Span| {
            let (from, to) = (s.from.max(self.pos), s.to.min(self.pos + WINDOW));
            if to > from {
                let y = FIRST + lane as f64 * LANE + 1.0;
                // 右邊留一條縫，一筆一筆才分得開
                let wide = (x(to) - x(from) - 0.5).max(0.5);
                fill(&mut out, x(from), y, wide, 18.0, color(s.kind));
            }
        };
        // 等資料的墊在下面，同一條上資料蓋得住
        for kind in [Step::Wait, Step::Close, Step::Open, Step::Data] {
            for s in spans.iter().filter(|s| s.kind == kind) {
                block(s.bank + 1, s);
                if kind == Step::Data {
                    block(0, s);
                }
            }
        }
        let tick = (self.pos / 50.0).ceil() as u32;
        for k in tick..=tick + 4 {
            let t = f64::from(k) * 50.0;
            if t > self.pos + WINDOW {
                break;
            }
            let at = x(t);
            segment(
                &mut out,
                (at, axis),
                (at, axis + 4.0),
                c.c.muted,
                1.0,
                false,
            );
            let align = if at > w - 40.0 {
                TextAlign::Right
            } else {
                TextAlign::Center
            };
            text(
                &mut out,
                format!("{t:.0}"),
                at,
                axis + 13.0,
                c.c.muted,
                align,
            );
        }
        let middle = x(self.pos + WINDOW / 2.0);
        segment(&mut out, (middle, FIRST), (middle, axis), c.c.fg, 1.0, true);

        // 中間那一刻的記憶體
        let (bank, open) = self.now(&spans);
        let title = match open {
            Some(row) => format!("中間那一刻：b{bank} 開著第 {} 列", row + 1),
            None => format!("中間那一刻：b{bank} 沒有列開著"),
        };
        text(&mut out, title, SIDE, axis + 36.0, c.c.fg, TextAlign::Left);
        let (left, wide) = (SIDE, (w - 2.0 * SIDE).min(220.0));
        for i in 0..8 {
            let y = axis + 48.0 + f64::from(i) * 10.0;
            if open.is_some_and(|r| r % 8 == i as usize) {
                fill(&mut out, left, y, wide, 9.0, c.z);
            } else {
                frame(&mut out, left, y, wide, 9.0, mix(c.c.bg, c.c.line, 0.9));
            }
        }
        let amp = axis + 132.0;
        frame(&mut out, left, amp - 2.0, wide, 14.0, c.c.muted);
        if open.is_some() {
            fill(&mut out, left + 2.0, amp, wide - 4.0, 10.0, c.z);
        }
        if left + wide + 90.0 <= w {
            text(
                &mut out,
                "感測放大器",
                left + wide + 8.0,
                amp + 5.0,
                c.c.muted,
                TextAlign::Left,
            );
        }
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "mode" => self.pick(index(v, 1) == 0, self.banks),
            "banks" => self.pick(self.row, index(v, BANKS.len() - 1)),
            "pos" => self.pos = v.clamp(0.0, self.most()),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"row": self.row, "banks": self.banks, "pos": self.pos, "last": self.last})
    }

    fn load(&mut self, v: &Value) {
        self.row = v["row"].as_bool().unwrap_or(self.row);
        self.banks = saved(v, "banks", self.banks, BANKS.len() - 1);
        self.pos = v["pos"].as_f64().unwrap_or(0.0).clamp(0.0, self.most());
        self.last = serde_json::from_value::<(bool, usize)>(v["last"].clone())
            .ok()
            .map(|(row, banks)| (row, banks.min(BANKS.len() - 1)));
    }

    fn seen(&self) -> Vec<String> {
        seen(Self::name(self.row, self.chosen()), self.parts())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    // mutation：tRAS、tRP、同組間隔、開列間隔、30 ns 4 列寫錯 → 對不上第二版的表
    #[test]
    fn 跟規格的表一樣() {
        for (row, banks, time, rate, used) in [
            (true, 1, "362.25", "2.83", "53"),
            (true, 2, "223.50", "4.58", "86"),
            (false, 1, "2945.25", "0.35", "7"),
            (false, 2, "1471.25", "0.70", "13"),
            (false, 4, "743.25", "1.38", "26"),
            (false, 8, "499.50", "2.05", "38"),
        ] {
            let s = sum(row, banks);
            let got = (
                format!("{:.2}", s.time),
                format!("{:.2}", s.rate),
                format!("{:.0}", s.used),
            );
            assert_eq!(
                got,
                (time.into(), rate.into(), used.into()),
                "{row} {banks}"
            );
        }
    }

    // mutation：換選項沒留上一次、同一列時 bank 數沒當 1、拉超過尾巴、重開掉了位置 → 紅
    #[test]
    fn 換選項留上一次_拉到底_重開接回() {
        let mut m = Math::new("dram", &json!({"mode": "row", "banks": 1})).unwrap();
        let say = |m: &Math| m.parts()[0].lines[3].value.clone();
        assert_eq!(say(&m), "同一塊連著讀，每筆要隔 5.25 ns");
        assert_eq!(m.parts()[0].lines[0].value, "362.25 ns");
        m.set("mode", 1.0);
        assert_eq!(say(&m), "在等關列、開列");
        m.set("banks", 3.0);
        assert_eq!(say(&m), "30 ns 裡已經開了 4 列，要等");
        m.set("mode", 0.0);
        assert_eq!(m.parts()[0].lines[0].value, "223.50 ns");
        // 上一次寫的是換之前那個
        let mut m = Math::new("dram", &json!({})).unwrap();
        m.set("mode", 1.0);
        assert_eq!(m.parts()[0].lines[0].value, "2945.25 ns");
        assert_eq!(
            m.parts()[0].lines[4].value,
            "同一列一直讀、1 個 bank：362.25 ns、2.83 GB/s、53%"
        );
        m.set("pos", 9999.0);
        super::super::tests::clean(&m, 1);
        let mut again = Math::new("dram", &json!({})).unwrap();
        again.load(&m.save());
        assert_eq!(again, m);
    }

    // mutation：窄螢幕字出界或疊在一起 → 紅
    #[test]
    fn 字在畫面裡_不互相疊() {
        for (row, banks) in [(true, 0), (false, 0), (false, 3)] {
            for pos in [0.0, 25.0, 140.0, 9999.0] {
                let mut d = Dram::new(&json!({}));
                (d.row, d.banks) = (row, banks);
                d.set("pos", pos);
                for w in [328.0, 800.0] {
                    let out = d.prims(0, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                    let areas: Vec<_> = (out.iter())
                        .filter_map(|p| match p {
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
                        let inside = a.1 >= 0.0 && a.2 <= w && a.3 >= 0.0 && a.4 <= d.height(0, w);
                        assert!(inside, "{row} {banks} {pos} {w} {} 出界 {a:?}", a.0);
                        for o in &areas[i + 1..] {
                            let hit = a.1 < o.2 && o.1 < a.2 && a.3 < o.4 && o.3 < a.4;
                            assert!(!hit, "{pos} {w} {} 疊到 {}", a.0, o.0);
                        }
                    }
                }
            }
        }
    }
}
