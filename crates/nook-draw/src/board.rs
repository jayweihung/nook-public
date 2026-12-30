//! 會亮的板子（#1147）：燈、一排燈、開關、七段顯示、紅綠燈。輸入只有「種類、名字、現在的值」，
//! 值由呼叫端照波形游標那一刻給；這裡只畫，不模擬、不讀檔。輸出 qt-chart 的 Prim（CSS 像素、pr=1）。
//! 亮、暗、x、z 除了顏色也各有形狀（x 寫字、z 虛線框），看不出顏色也分得出來。
use std::f64::consts::TAU;

use qt_chart::render::text::{make_font, TextMeasurer};
use qt_chart::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};

use crate::wave::{clip, css, mix, WaveColors};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// 一顆燈（看最低位）
    Led,
    /// 一排燈，下面寫十六進位
    Leds,
    /// 撥動開關，幾位就幾個
    Switch,
    /// 七段顯示：給 7 位是各段的值（左到右 g f e d c b a，1＝亮）；6 位以下當數值，畫那個十六進位字
    SevenSeg,
    /// 紅綠燈：3 位，左到右是紅、黃、綠
    Traffic,
    /// 掃描螢幕：`bits` 是空白隔開的五個值 x、y、亮不亮、hsync、vsync（後兩個 0＝同步中）。
    /// 左上角 `width`×`height` 格看得到，含空白區一共 `cols`×`rows`
    Screen {
        width: u32,
        height: u32,
        cols: u32,
        rows: u32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub kind: Kind,
    pub name: String,
    /// 現在的值，高位在左，一位一個字元：0 1 x z（大寫也行，其他當 x）。空字串當還沒有值（x）
    pub bits: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board {
    pub parts: Vec<Part>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Bit {
    Off,
    On,
    X,
    Z,
}

/// 一個零件最多畫幾位（再多的高位不畫）
const MAX_BITS: usize = 64;
use crate::shape::R;

const PAD: f64 = 8.0;
const GAP: f64 = 12.0;
const NAME_H: f64 = 18.0;
const CELL_W: f64 = 64.0;
/// 兩排 8 顆燈在摺疊機外螢幕（寬 475）並排得下
const LAMP_W: f64 = 27.0;
const LAMP_H: f64 = 30.0;
const SWITCH_W: f64 = 34.0;
const SWITCH_H: f64 = 58.0;
const HEX_H: f64 = 18.0;
/// 螢幕一格最大多大
const PIXEL: f64 = 16.0;
const FONT_PX: f64 = 12.0;
const RED: u32 = 0xe5484d;
const YELLOW: u32 = 0xf5b301;
const GREEN: u32 = 0x30a46c;

impl Part {
    /// 高位在前
    fn states(&self) -> Vec<Bit> {
        let mut v: Vec<Bit> = self
            .bits
            .chars()
            .map(|c| match c {
                '0' => Bit::Off,
                '1' => Bit::On,
                'z' | 'Z' => Bit::Z,
                _ => Bit::X,
            })
            .collect();
        if v.is_empty() {
            v.push(Bit::X);
        }
        let skip = v.len().saturating_sub(MAX_BITS);
        v.split_off(skip)
    }
}

/// 十六進位，照 Verilog `%h`：一位數裡全是 x 寫 x、有一些是 x 寫 X；z 同理（有 x 先算 x）
fn hex(bits: &[Bit]) -> String {
    let first = match bits.len() % 4 {
        0 => 4,
        n => n,
    };
    let mut out = String::new();
    let mut at = 0;
    let mut len = first;
    while at < bits.len() {
        let d = &bits[at..(at + len).min(bits.len())];
        let count = |k: Bit| d.iter().filter(|b| **b == k).count();
        out.push(match (count(Bit::X), count(Bit::Z)) {
            (0, 0) => {
                let n = d.iter().fold(0, |a, b| a * 2 + u32::from(*b == Bit::On));
                char::from_digit(n, 16).map_or('?', |c| c.to_ascii_uppercase())
            }
            (x, _) if x == d.len() => 'x',
            (0, z) if z == d.len() => 'z',
            (0, _) => 'Z',
            _ => 'X',
        });
        at += len;
        len = 4;
    }
    out
}

/// 0–F 要亮哪幾段（bit 0＝a … bit 6＝g）
const DIGITS: [u8; 16] = [
    0x3f, 0x06, 0x5b, 0x4f, 0x66, 0x6d, 0x7d, 0x07, 0x7f, 0x6f, 0x77, 0x7c, 0x39, 0x5e, 0x79, 0x71,
];

/// 零件在畫面上的位置
struct Cell {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    /// 一排最多幾位（燈和開關）
    per: usize,
}

/// 一個零件佔多大：(寬, 高, 一排幾位)。位數多的照畫面寬度換行，每行是 4 的倍數
fn size(kind: Kind, n: usize, room: f64) -> (f64, f64, usize) {
    let row = |unit: f64| {
        let fit = (room / unit) as usize;
        let per = if n <= fit { n } else { (fit / 4 * 4).max(4) };
        ((per as f64 * unit).max(CELL_W), per, n.div_ceil(per) as f64)
    };
    match kind {
        Kind::Led => (CELL_W, NAME_H + 40.0, 1),
        Kind::SevenSeg => (CELL_W, NAME_H + 62.0, 1),
        Kind::Traffic => (CELL_W, NAME_H + 88.0, 1),
        Kind::Screen { cols, rows, .. } => {
            let px = PIXEL.min(room / cols as f64);
            // 下面那行「換行」要寫得下
            let w = (px * cols as f64).max(3.0 * CELL_W);
            (w, NAME_H + px * rows as f64 + HEX_H, 1)
        }
        Kind::Leds => {
            let (w, per, lines) = row(LAMP_W);
            (w, NAME_H + lines * LAMP_H + HEX_H, per)
        }
        Kind::Switch => {
            let (w, per, lines) = row(SWITCH_W);
            (w, NAME_H + lines * SWITCH_H, per)
        }
    }
}

/// 一排第 i 個的左上角（在 cell 裡、名字底下；不滿一排的靠左）
fn slot(cell: &Cell, i: usize, n: usize, unit_w: f64, unit_h: f64) -> (f64, f64) {
    let used = n.min(cell.per) as f64 * unit_w;
    (
        cell.x + (cell.w - used) / 2.0 + (i % cell.per) as f64 * unit_w,
        cell.y + NAME_H + (i / cell.per) as f64 * unit_h,
    )
}

fn font(px: f64, weight: Option<u32>) -> String {
    let f = make_font(px, "sans-serif", None);
    match weight {
        Some(w) => format!("{w} {f}"),
        None => f,
    }
}

fn label(s: String, x: f64, y: f64, f: String, color: u32) -> Prim {
    Prim::Text {
        text: s,
        x,
        y,
        font: f,
        color: css(color),
        align: TextAlign::Center,
        baseline: TextBaseline::Middle,
    }
}

fn outline(path: Vec<PathOp>, color: u32, dashed: bool) -> Prim {
    Prim::Stroke {
        path,
        color: css(color),
        width: 1.5,
        dash: if dashed { vec![3.0, 3.0] } else { vec![] },
        cap: LineCap::Butt,
    }
}

fn circle(cx: f64, cy: f64, r: f64) -> Vec<PathOp> {
    vec![
        PathOp::MoveTo(cx + r, cy),
        PathOp::Arc(cx, cy, r, 0.0, TAU, false),
        PathOp::Close,
    ]
}

fn pill(x: f64, y: f64, w: f64, h: f64, r: f64) -> Vec<PathOp> {
    vec![PathOp::RoundRect(x, y, w, h, [r; 4]), PathOp::Close]
}

/// 一顆燈：亮＝實心加外圈、暗＝淡底細框、x＝紅底寫 x、z＝虛線框寫 z
fn lamp(out: &mut Vec<Prim>, cx: f64, cy: f64, r: f64, b: Bit, lit: u32, c: &WaveColors) {
    let col = &c.c;
    let fill = match b {
        Bit::On => lit,
        Bit::Off => mix(col.bg, lit, 0.18),
        Bit::X => mix(col.bg, c.x, 0.3),
        Bit::Z => col.bg,
    };
    if b == Bit::On {
        out.push(Prim::Fill {
            path: circle(cx, cy, r + 3.0),
            color: css(mix(col.bg, lit, 0.35)),
        });
    }
    out.push(Prim::Fill {
        path: circle(cx, cy, r),
        color: css(fill),
    });
    let (edge, mark) = match b {
        Bit::On => (lit, None),
        Bit::Off => (mix(col.bg, col.muted, 0.8), None),
        Bit::X => (c.x, Some(("x", c.x))),
        Bit::Z => (c.z, Some(("z", c.z))),
    };
    out.push(outline(circle(cx, cy, r), edge, b == Bit::Z));
    if let Some((s, color)) = mark {
        out.push(label(s.into(), cx, cy, font(r * 1.2, Some(600)), color));
    }
}

fn switch(out: &mut Vec<Prim>, x: f64, y: f64, b: Bit, c: &WaveColors) {
    let col = &c.c;
    let (tx, ty, tw, th) = (x + 7.0, y + 2.0, 20.0, 38.0);
    let track = match b {
        Bit::On => mix(col.bg, col.accent, 0.45),
        Bit::Off => mix(col.bg, col.muted, 0.25),
        Bit::X => mix(col.bg, c.x, 0.3),
        Bit::Z => col.bg,
    };
    out.push(Prim::Fill {
        path: pill(tx, ty, tw, th, 10.0),
        color: css(track),
    });
    let edge = match b {
        Bit::On => col.accent,
        Bit::Off => col.muted,
        Bit::X => c.x,
        Bit::Z => c.z,
    };
    out.push(outline(pill(tx, ty, tw, th, 10.0), edge, b == Bit::Z));
    // 上面是 1、下面是 0；不知道就停在中間
    let knob = match b {
        Bit::On => ty + 10.0,
        Bit::Off => ty + th - 10.0,
        _ => ty + th / 2.0,
    };
    out.push(Prim::Fill {
        path: circle(tx + tw / 2.0, knob, 8.0),
        color: css(if b == Bit::On { col.accent } else { col.fg }),
    });
    let (s, color) = match b {
        Bit::On => ("1", col.fg),
        Bit::Off => ("0", col.muted),
        Bit::X => ("x", c.x),
        Bit::Z => ("z", c.z),
    };
    out.push(label(
        s.into(),
        tx + tw / 2.0,
        y + 49.0,
        font(FONT_PX, None),
        color,
    ));
}

fn seven(out: &mut Vec<Prim>, cx: f64, top: f64, states: &[Bit], c: &WaveColors) {
    let col = &c.c;
    let (w, h, t) = (30.0, 54.0, 6.0);
    let (x, y) = (cx - w / 2.0, top + 2.0);
    // a b c d e f g
    let boxes = [
        (x + t / 2.0, y, w - t, t),
        (x + w - t, y + t / 2.0, t, (h - t) / 2.0),
        (x + w - t, y + h / 2.0, t, (h - t) / 2.0),
        (x + t / 2.0, y + h - t, w - t, t),
        (x, y + h / 2.0, t, (h - t) / 2.0),
        (x, y + t / 2.0, t, (h - t) / 2.0),
        (x + t / 2.0, y + (h - t) / 2.0, w - t, t),
    ];
    let mut segs = [Bit::Off; 7];
    let mut unknown = None;
    if states.len() >= 7 {
        for (i, b) in states.iter().rev().take(7).enumerate() {
            segs[i] = *b;
        }
    } else if let Some(n) = states.iter().try_fold(0usize, |a, b| match b {
        Bit::Off => Some(a * 2),
        Bit::On => Some(a * 2 + 1),
        _ => None,
    }) {
        // 4 位以上只看最低 4 位
        let on = DIGITS[n % 16];
        for (i, s) in segs.iter_mut().enumerate() {
            if on >> i & 1 == 1 {
                *s = Bit::On;
            }
        }
    } else {
        let k = if states.contains(&Bit::X) {
            Bit::X
        } else {
            Bit::Z
        };
        unknown = Some(k);
    }
    for (b, (sx, sy, sw, sh)) in segs.iter().zip(boxes) {
        let path = pill(sx + 0.5, sy + 0.5, sw - 1.0, sh - 1.0, 2.0);
        let fill = match b {
            Bit::On => col.accent,
            Bit::Off => mix(col.bg, col.muted, 0.22),
            Bit::X => mix(col.bg, c.x, 0.5),
            Bit::Z => col.bg,
        };
        out.push(Prim::Fill {
            path: path.clone(),
            color: css(fill),
        });
        if *b == Bit::Z {
            out.push(outline(path, c.z, true));
        }
    }
    // 整個數值不知道（或各段裡有 x、z）：中間大字寫出來
    let mark = unknown.or_else(|| [Bit::X, Bit::Z].into_iter().find(|k| segs.contains(k)));
    if let Some(k) = mark {
        let (s, color) = if k == Bit::X { ("x", c.x) } else { ("z", c.z) };
        let bh = 24.0;
        out.push(Prim::Fill {
            path: pill(cx - 10.0, y + h / 2.0 - bh / 2.0, 20.0, bh, 4.0),
            color: css(col.bg),
        });
        out.push(label(
            s.into(),
            cx,
            y + h / 2.0,
            font(22.0, Some(700)),
            color,
        ));
    }
}

fn traffic(out: &mut Vec<Prim>, cx: f64, top: f64, states: &[Bit], c: &WaveColors) {
    let col = &c.c;
    out.push(Prim::Fill {
        path: pill(cx - 16.0, top, 32.0, 86.0, R as f64),
        color: css(mix(col.bg, col.fg, 0.08)),
    });
    out.push(outline(
        pill(cx - 16.0, top, 32.0, 86.0, R as f64),
        col.line,
        false,
    ));
    // 位數不足的高位算 x
    let n = states.len();
    for (i, lit) in [RED, YELLOW, GREEN].into_iter().enumerate() {
        let b = (n + i)
            .checked_sub(3)
            .and_then(|k| states.get(k))
            .copied()
            .unwrap_or(Bit::X);
        lamp(out, cx, top + 16.0 + i as f64 * 27.0, 9.0, b, lit, c);
    }
}

/// 整格亮的＝現在掃到而且亮著；空心圈＝掃到但在熄著（空白區）。這一張掃過的格子留淡色。
/// 只看 x、y 現在的值就知道掃過哪些：一行一行、由左到右
fn screen(out: &mut Vec<Prim>, cell: &Cell, kind: Kind, bits: &str, c: &WaveColors) {
    let Kind::Screen {
        width,
        height,
        cols,
        rows,
    } = kind
    else {
        return;
    };
    let col = &c.c;
    let v: Vec<&str> = bits.split(' ').collect();
    let at = |i: usize| v.get(i).copied().unwrap_or("x");
    let num = |i| u32::from_str_radix(at(i), 2).ok();
    let (x, y) = (num(0), num(1));
    let px = (cell.h - NAME_H - HEX_H) / rows as f64;
    let (left, top) = (cell.x + (cell.w - px * cols as f64) / 2.0, cell.y + NAME_H);
    // 掃到第幾格了；x、y 還不知道或超出範圍就沒有游標
    let now = match (x, y) {
        (Some(x), Some(y)) if x < cols && y < rows => Some(y * cols + x),
        _ => None,
    };
    for j in 0..rows {
        for i in 0..cols {
            let seen = now.is_some_and(|n| j * cols + i < n);
            let fill = match (i < width && j < height, seen) {
                (true, false) => mix(col.bg, col.muted, 0.22),
                (true, true) => mix(col.bg, col.accent, 0.45),
                (false, false) => mix(col.bg, col.muted, 0.11),
                (false, true) => mix(col.bg, col.accent, 0.22),
            };
            let (sx, sy) = (left + i as f64 * px, top + j as f64 * px);
            out.push(Prim::Fill {
                path: pill(sx + 0.5, sy + 0.5, px - 1.0, px - 1.0, 2.0),
                color: css(fill),
            });
        }
    }
    // 看得到的範圍框起來
    out.push(outline(
        pill(left, top, px * width as f64, px * height as f64, 2.0),
        col.fg,
        false,
    ));
    if let (Some(_), Some(x), Some(y)) = (now, x, y) {
        let (sx, sy) = (left + x as f64 * px, top + y as f64 * px);
        let (cx, cy) = (sx + px / 2.0, sy + px / 2.0);
        match at(2) {
            "1" => {
                out.push(Prim::Fill {
                    path: pill(sx - 2.0, sy - 2.0, px + 4.0, px + 4.0, 4.0),
                    color: css(mix(col.bg, col.accent, 0.5)),
                });
                out.push(Prim::Fill {
                    path: pill(sx + 0.5, sy + 0.5, px - 1.0, px - 1.0, 2.0),
                    color: css(col.accent),
                });
            }
            "0" => out.push(outline(circle(cx, cy, px * 0.32), col.fg, false)),
            _ => out.push(label("x".into(), cx, cy, font(px * 0.7, Some(600)), c.x)),
        }
    }
    let (s, color) = match (now, at(3), at(4), at(2)) {
        (None, ..) => ("還沒掃到畫面裡", col.muted),
        (_, "0", "0", _) => ("換行 hsync・換張 vsync", col.fg),
        (_, _, "0", _) => ("換張 vsync", col.fg),
        (_, "0", _, _) => ("換行 hsync", col.fg),
        (_, _, _, "1") => ("亮著", col.accent),
        (_, _, _, "0") => ("空白，不亮", col.muted),
        _ => ("亮不亮還不知道", c.x),
    };
    out.push(label(
        s.into(),
        cell.x + cell.w / 2.0,
        cell.y + cell.h - HEX_H / 2.0 + 2.0,
        font(FONT_PX, Some(600)),
        color,
    ));
}

impl Board {
    /// 照畫面寬度由左到右排、放不下換行；回每個零件的位置和總高
    fn layout(&self, w: f64) -> (Vec<Cell>, f64) {
        let room = (w - 2.0 * PAD).max(4.0 * SWITCH_W);
        let (mut x, mut y, mut tall) = (PAD, PAD, 0.0f64);
        let mut cells = vec![];
        for p in &self.parts {
            let (cw, ch, per) = size(p.kind, p.states().len(), room);
            if x > PAD && x + cw > w - PAD {
                (x, y, tall) = (PAD, y + tall + GAP, 0.0);
            }
            cells.push(Cell {
                x,
                y,
                w: cw,
                h: ch,
                per,
            });
            x += cw + GAP;
            tall = tall.max(ch);
        }
        (cells, y + tall + PAD)
    }

    /// 全部排成一排要多寬
    pub fn width(&self) -> f64 {
        let cell = |p: &Part| size(p.kind, p.states().len(), f64::INFINITY).0 + GAP;
        2.0 * PAD - GAP + self.parts.iter().map(cell).sum::<f64>()
    }

    /// 這個寬度下整塊板子多高
    pub fn height(&self, w: f64) -> f64 {
        self.layout(w).1
    }

    /// 點到哪裡：(第幾個零件, 開關和一排燈是第幾位、0＝最低位)。點在空白回 None
    pub fn hit(&self, w: f64, x: f64, y: f64) -> Option<(usize, Option<usize>)> {
        let (cells, _) = self.layout(w);
        let (i, cell) = cells
            .iter()
            .enumerate()
            .find(|(_, c)| x >= c.x && x < c.x + c.w && y >= c.y && y < c.y + c.h)?;
        let p = &self.parts[i];
        let (uw, uh) = match p.kind {
            Kind::Leds => (LAMP_W, LAMP_H),
            Kind::Switch => (SWITCH_W, SWITCH_H),
            _ => return Some((i, None)),
        };
        let n = p.states().len();
        let bit = (0..n).find(|&k| {
            let (sx, sy) = slot(cell, k, n, uw, uh);
            x >= sx && x < sx + uw && y >= sy && y < sy + uh
        });
        Some((i, bit.map(|k| n - 1 - k)))
    }

    pub fn prims(&self, w: f64, c: &WaveColors, m: &dyn TextMeasurer) -> Vec<Prim> {
        let col = &c.c;
        let (cells, _) = self.layout(w);
        let name_font = font(FONT_PX, None);
        let mut out = vec![];
        for (p, cell) in self.parts.iter().zip(&cells) {
            let states = p.states();
            let n = states.len();
            let cx = cell.x + cell.w / 2.0;
            let top = cell.y + NAME_H;
            out.push(label(
                clip(m, &p.name, &name_font, cell.w + GAP - 4.0),
                cx,
                cell.y + NAME_H / 2.0 - 2.0,
                name_font.clone(),
                col.muted,
            ));
            let low = states[n - 1];
            match p.kind {
                Kind::Led => lamp(&mut out, cx, top + 18.0, 14.0, low, col.accent, c),
                Kind::Leds => {
                    for (k, b) in states.iter().enumerate() {
                        let (x, y) = slot(cell, k, n, LAMP_W, LAMP_H);
                        lamp(
                            &mut out,
                            x + LAMP_W / 2.0,
                            y + LAMP_H / 2.0,
                            9.0,
                            *b,
                            col.accent,
                            c,
                        );
                    }
                    out.push(label(
                        format!("{n}'h{}", hex(&states)),
                        cx,
                        cell.y + cell.h - HEX_H / 2.0,
                        font(13.0, Some(600)),
                        col.fg,
                    ));
                }
                Kind::Switch => {
                    for (k, b) in states.iter().enumerate() {
                        let (x, y) = slot(cell, k, n, SWITCH_W, SWITCH_H);
                        switch(&mut out, x, y, *b, c);
                    }
                }
                Kind::SevenSeg => seven(&mut out, cx, top, &states, c),
                Kind::Traffic => traffic(&mut out, cx, top, &states, c),
                Kind::Screen { .. } => screen(&mut out, cell, p.kind, &p.bits, c),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chip_theme::COLORS;
    use qt_chart::render::text::FixedWidthMeasurer as M;

    const C: WaveColors = WaveColors {
        c: COLORS,
        x: RED,
        z: YELLOW,
    };

    fn part(kind: Kind, bits: &str) -> Part {
        Part {
            kind,
            name: "q".into(),
            bits: bits.into(),
        }
    }

    fn h(bits: &str) -> String {
        hex(&part(Kind::Leds, bits).states())
    }

    #[test]
    fn hex_like_verilog() {
        assert_eq!(h("00111111"), "3F");
        assert_eq!(h("101"), "5");
        assert_eq!(h("11010"), "1A");
        assert_eq!(h("xxxx0001"), "x1");
        assert_eq!(h("0x00zzzz"), "Xz");
        assert_eq!(h("0z00"), "Z");
        assert_eq!(h(""), "x");
    }

    #[test]
    fn four_states_draw_differently() {
        for kind in [
            Kind::Led,
            Kind::Leds,
            Kind::Switch,
            Kind::SevenSeg,
            Kind::Traffic,
        ] {
            let all: Vec<Vec<Prim>> = ["0", "1", "x", "z"]
                .iter()
                .map(|v| {
                    let bits = v.repeat(if kind == Kind::Traffic { 3 } else { 1 });
                    Board {
                        parts: vec![part(kind, &bits)],
                    }
                    .prims(360.0, &C, &M)
                })
                .collect();
            for a in 0..4 {
                for b in a + 1..4 {
                    assert_ne!(all[a], all[b], "{kind:?} {a} {b}");
                }
            }
        }
    }

    #[test]
    fn wraps_inside_the_width_and_hits_the_right_bit() {
        let board = Board {
            parts: vec![
                part(Kind::Leds, &"1".repeat(32)),
                part(Kind::Switch, "0001"),
                part(Kind::Led, "1"),
            ],
        };
        for w in [320.0, 360.0, 1200.0] {
            let (cells, height) = board.layout(w);
            assert!(cells.iter().all(|c| c.x + c.w <= w && c.y + c.h < height));
        }
        let (cells, _) = board.layout(360.0);
        // 開關最右邊那個是第 0 位、最左邊是第 3 位
        let (x, y) = slot(&cells[1], 3, 4, SWITCH_W, SWITCH_H);
        assert_eq!(board.hit(360.0, x + 3.0, y + 3.0), Some((1, Some(0))));
        let (x, y) = slot(&cells[1], 0, 4, SWITCH_W, SWITCH_H);
        assert_eq!(board.hit(360.0, x + 3.0, y + 3.0), Some((1, Some(3))));
        assert_eq!(board.hit(360.0, 359.0, 0.0), None);
    }

    const VGA: Kind = Kind::Screen {
        width: 8,
        height: 4,
        cols: 16,
        rows: 8,
    };

    fn vga(bits: &str, w: f64) -> Vec<Prim> {
        let parts = vec![part(VGA, bits)];
        Board { parts }.prims(w, &C, &M)
    }

    fn texts(p: &[Prim]) -> Vec<&str> {
        (p.iter())
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn filled(p: &[Prim], color: u32) -> usize {
        (p.iter())
            .filter(|p| matches!(p, Prim::Fill { color: k, .. } if *k == css(color)))
            .count()
    }

    // mutation：掃過的連現在這格也算 → 18；不看 on → 空白那張也有實心格
    #[test]
    fn 螢幕照掃到哪格畫() {
        let (bg, accent) = (C.c.bg, C.c.accent);
        // 第 1 行第 1 格：前面 17 格掃過，其中看得到的 8＋1 格
        let p = vga("1 1 1 1 1", 360.0);
        assert_eq!(filled(&p, mix(bg, accent, 0.45)), 9);
        assert_eq!(filled(&p, mix(bg, accent, 0.22)), 8);
        assert_eq!(filled(&p, accent), 1);
        assert_eq!(texts(&p), ["q", "亮著"]);
        let p = vga("1010 1 0 0 1", 360.0);
        assert_eq!(filled(&p, accent), 0);
        assert_eq!(texts(&p), ["q", "換行 hsync"]);
        assert_eq!(texts(&vga("0 101 0 1 0", 360.0)), ["q", "換張 vsync"]);
        for none in ["x x x x x", "10000 0 0 1 1", ""] {
            let p = vga(none, 360.0);
            assert_eq!(texts(&p), ["q", "還沒掃到畫面裡"], "{none:?}");
            assert_eq!(filled(&p, mix(bg, accent, 0.45)), 0);
        }
    }

    #[test]
    fn 窄畫面螢幕縮格子不超出() {
        let board = Board {
            parts: vec![part(VGA, "0 0 1 1 1")],
        };
        for w in [260.0, 320.0, 1200.0] {
            let (cells, _) = board.layout(w);
            assert!(cells[0].x + cells[0].w <= w, "{w}");
        }
        assert_eq!(board.layout(1200.0).0[0].w, 16.0 * PIXEL);
    }

    #[test]
    fn huge_width_is_capped() {
        let p = part(Kind::Leds, &"1".repeat(100_000));
        assert_eq!(p.states().len(), MAX_BITS);
    }
}
