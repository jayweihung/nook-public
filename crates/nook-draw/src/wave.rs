//! 波形檢視器（#680 7a）：每列一個訊號，1 位元畫高低線（x 紅、z 黃），多位元畫匯流排格子寫十六進位，
//! 太密的地方畫一塊陰影；上方時間軸、一條游標。輸出 qt-chart 的 Prim（CSS 像素、pr=1）。
//! 段怎麼切、游標值怎麼算由 core 做（照時間窗和像素寬，每個像素最多一個轉換）；這裡只畫，不讀檔、不算值。
use nook_core::wave::{exact_time, scale_of};
use std::sync::atomic::{AtomicU32, Ordering};

use qt_chart::render::text::{make_font, TextMeasurer};
use qt_chart::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};

use crate::stats::Colors;

/// 左邊名字欄寬（寬螢幕；窄的用 `label_w(w)`）
pub const LABEL_W: f64 = 168.0;
/// 畫面窄於這個（CSS 像素）名字欄就縮
const NARROW_W: f64 = 560.0;

/// 這個畫面寬度下的名字欄寬：寬螢幕固定 `LABEL_W`；窄螢幕（手機直立）縮成約三成、不小於 84，
/// 圖區才有地方。桌面（寬度都大於 `NARROW_W`）結果不變。
pub fn label_w(w: f64) -> f64 {
    fit_label(LABEL_SET.load(Ordering::Relaxed), w)
}

/// 名字欄自己定的寬（電腦版拖出來的）；0 是沒定，照畫面寬自動
static LABEL_SET: AtomicU32 = AtomicU32::new(0);

/// 定名字欄的寬，`None` 回到自動；跟原本不一樣才回 true（圖要重算）
pub fn set_label_w(w: Option<f32>) -> bool {
    let w = w.map_or(0, |w| w.round().max(1.0) as u32);
    LABEL_SET.swap(w, Ordering::Relaxed) != w
}

/// 名字欄最多佔畫面一半，圖區不會被擠掉
pub fn label_max(w: f64) -> f64 {
    (w * 0.5).max(84.0)
}

fn fit_label(set: u32, w: f64) -> f64 {
    if set > 0 {
        f64::from(set).clamp(84.0, label_max(w))
    } else if w >= NARROW_W {
        LABEL_W
    } else {
        (w * 0.3).clamp(84.0, LABEL_W)
    }
}
/// 上面時間軸那一條
pub const AXIS_H: f64 = 22.0;
/// 一列的高（含上下留白）
pub const ROW_H: f64 = 28.0;
/// 一列裡波形上下各留
const PAD: f64 = 5.0;
/// 匯流排格子兩端的斜邊
const SLANT: f64 = 3.0;
const FONT_PX: f64 = 11.0;
/// 時間軸刻度大約隔多遠（像素）
const TICK_PX: f64 = 90.0;

/// 畫面這一段（t0、t1 用檔案的時間單位）
#[derive(Clone, Debug, PartialEq)]
pub struct WaveView {
    pub t0: u64,
    pub t1: u64,
    /// "ns" 之類，只在時間軸左上寫一次
    pub unit: String,
    pub cursor: Option<u64>,
    /// 第二條游標：兩條都有時畫中間一塊底色和時間差
    pub cursor2: Option<u64>,
    /// 選取的那一列：名字欄和整列畫淡淡的 accent 底（像 GTKWave 的反白）
    pub sel: Option<usize>,
    /// 書籤（時間，名字）：一條直線加頂端小旗寫名字，顏色跟游標分開；窗外的不畫
    pub marks: Vec<(u64, String)>,
    pub rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub name: String,
    pub width: u32,
    /// 游標那一刻的值（core 算好的字串，沒游標或沒值就 None）
    pub value: Option<String>,
    /// 照時間排好、互不重疊的段
    pub segs: Vec<Seg>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Seg {
    pub t0: u64,
    pub t1: u64,
    pub v: Val,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    /// 0 或 1
    Bit(u8),
    X,
    Z,
    /// 照那一列的進位寫好的字串（core 給：hex／dec／signed／bin）
    Bus(String),
    /// 不是照進位寫的字（字串、實數、協定翻譯）：放不下就不寫，不動前面的 0
    Text(String),
    /// 這一段太密，畫成一塊陰影
    Dense,
}

/// 波形用的顏色：基本五色加 x、z
#[derive(Clone, Copy, Debug)]
pub struct WaveColors {
    pub c: Colors,
    /// x（未知）：紅
    pub x: u32,
    /// z（高阻）：黃
    pub z: u32,
}

pub(crate) fn css(c: u32) -> String {
    format!("#{:06x}", c & 0xff_ffff)
}

pub(crate) fn mix(a: u32, b: u32, t: f64) -> u32 {
    let ch = |c: u32, s: u32| ((c >> s) & 0xff) as f64;
    [16, 8, 0].iter().fold(0, |acc, &s| {
        acc | (((ch(a, s) + (ch(b, s) - ch(a, s)) * t).round() as u32) << s)
    })
}

fn font() -> String {
    make_font(FONT_PX, "sans-serif", None)
}

fn text(s: String, x: f64, y: f64, color: u32, align: TextAlign) -> Prim {
    Prim::Text {
        text: s,
        x,
        y,
        font: font(),
        color: css(color),
        align,
        baseline: TextBaseline::Alphabetic,
    }
}

fn stroke(path: Vec<PathOp>, color: u32, width: f64) -> Prim {
    Prim::Stroke {
        path,
        color: css(color),
        width,
        dash: vec![],
        cap: LineCap::Butt,
    }
}

/// 整張波形要多高（軸＋每列）
pub fn height(rows: usize) -> f64 {
    AXIS_H + rows as f64 * ROW_H
}

/// 刻度間距：1、2、5 × 10^k，大約 `TICK_PX` 一格；至少 1
fn tick_step(span: u64, plot_w: f64) -> u64 {
    let want = (span as f64 / (plot_w / TICK_PX).max(1.0)).max(1.0);
    let mag = 10f64.powf(want.log10().floor());
    let m = want / mag;
    // 取最近的 1、2、5、10（不是往上進位：往上會讓刻度比想要的稀一半）
    let nice = if m <= 1.5 {
        1.0
    } else if m <= 3.5 {
        2.0
    } else if m <= 7.5 {
        5.0
    } else {
        10.0
    };
    ((nice * mag) as u64).max(1)
}

/// 字太長塞不進 `max` 寬，後面用「…」；一個字都放不下就空字串
/// 窄的名字欄放不下時，階層名字（tb.dut.count）從前面丟掉上層，留最後面分得出來的部分（…dut.count）
fn clip_path(m: &dyn TextMeasurer, s: &str, f: &str, max: f64) -> String {
    let mut rest = s;
    while m.measure(rest, f).width > max {
        match rest.split_once('.') {
            Some((_, r)) if !r.is_empty() => {
                rest = r;
                let t = format!("…{rest}");
                if m.measure(&t, f).width <= max {
                    return t;
                }
            }
            _ => break,
        }
    }
    clip(m, rest, f, max)
}

/// 照位元寬補的 0 拿掉（全是 0 留一位）
fn no_leading_zeros(v: &str) -> &str {
    let t = v.trim_start_matches('0');
    if t.is_empty() && !v.is_empty() {
        &v[v.len() - 1..]
    } else {
        t
    }
}

pub(crate) fn clip(m: &dyn TextMeasurer, s: &str, f: &str, max: f64) -> String {
    if m.measure(s, f).width <= max {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    for n in (1..chars.len()).rev() {
        let t: String = chars[..n].iter().collect::<String>() + "…";
        if m.measure(&t, f).width <= max {
            return t;
        }
    }
    String::new()
}

impl WaveView {
    fn plot_w(w: f64) -> f64 {
        (w - label_w(w)).max(1.0)
    }

    fn x_at(&self, t: u64, w: f64) -> f64 {
        let span = self.t1.saturating_sub(self.t0).max(1) as f64;
        let k = (t.saturating_sub(self.t0) as f64 / span).clamp(0.0, 1.0);
        label_w(w) + k * Self::plot_w(w)
    }

    /// 畫面 x 對到的時間（點一下放游標）；點在名字欄或畫面外回 None
    pub fn time_at(&self, w: f64, x: f64) -> Option<u64> {
        if x < label_w(w) || x > w {
            return None;
        }
        let k = (x - label_w(w)) / Self::plot_w(w);
        let span = self.t1.saturating_sub(self.t0);
        // 時間範圍接近 u64::MAX 時浮點捨入可能多 1，飽和不溢位
        Some(
            self.t0
                .saturating_add((k * span as f64).round() as u64)
                .min(self.t1),
        )
    }

    /// 點在第幾列（點名字欄選列）；軸上或底下回 None
    pub fn row_at(&self, y: f64) -> Option<usize> {
        let i = ((y - AXIS_H) / ROW_H).floor();
        (i >= 0.0 && (i as usize) < self.rows.len()).then_some(i as usize)
    }

    pub fn prims(&self, w: f64, c: &WaveColors, m: &dyn TextMeasurer) -> Vec<Prim> {
        let h = height(self.rows.len());
        let col = &c.c;
        let f = font();
        let mut out = vec![];
        // 時間軸：刻度、細格線穿過每一列
        let step = tick_step(self.t1.saturating_sub(self.t0), Self::plot_w(w));
        out.push(Prim::Rect {
            x: label_w(w),
            y: AXIS_H - 1.0,
            w: Self::plot_w(w),
            h: 1.0,
            color: css(col.line),
        });
        // 單位認得就直接寫「200 ns」，不用拿刻度乘左上的單位；不認得的照原數字、左上寫單位
        let scale = scale_of(&self.unit);
        let say = |t: u64| match scale {
            Some(_) => exact_time(scale, t),
            None => t.to_string(),
        };
        let inside = |c: Option<u64>| c.filter(|t| (self.t0..=self.t1).contains(t));
        // 軸上游標的反白小標籤：字、左緣、寬；太靠右就靠左貼
        let tags: Vec<_> = [inside(self.cursor), inside(self.cursor2)]
            .into_iter()
            .flatten()
            .map(|cur| {
                let (x, label) = (self.x_at(cur, w), say(cur));
                let lw = m.measure(&label, &f).width + 8.0;
                let lx = if x + lw > w { x - lw } else { x };
                (x, label, lx, lw)
            })
            .collect();
        // 上一個刻度字的右緣：字變長了，擠到就跳過
        let mut taken = 0.0;
        // t1 靠近 u64::MAX 時乘法、加法會溢位：溢位就停，不繞回成無窮迴圈
        let mut next = self.t0.div_ceil(step).checked_mul(step);
        while let Some(t) = next.filter(|t| *t <= self.t1) {
            let x = self.x_at(t, w);
            out.push(Prim::Rect {
                x: x - 0.5,
                y: AXIS_H - 4.0,
                w: 1.0,
                h: h - AXIS_H + 4.0,
                color: css(mix(col.bg, col.line, 0.6)),
            });
            // 太靠右的標籤會被切掉、被游標標籤蓋到的會露半截字，都跳過
            let tick = say(t);
            let end = x + 3.0 + m.measure(&tick, &f).width;
            let hidden = (tags.iter()).any(|(_, _, lx, lw)| x + 3.0 < lx + lw && end > *lx);
            if x >= taken && end <= w && !hidden {
                taken = end + 4.0;
                out.push(text(
                    tick,
                    x + 3.0,
                    AXIS_H - 8.0,
                    col.muted,
                    TextAlign::Left,
                ));
            }
            next = t.checked_add(step);
        }
        if scale.is_none() {
            out.push(text(
                self.unit.clone(),
                6.0,
                AXIS_H - 8.0,
                col.muted,
                TextAlign::Left,
            ));
        }

        for (i, row) in self.rows.iter().enumerate() {
            let top = AXIS_H + i as f64 * ROW_H;
            if self.sel == Some(i) {
                out.push(Prim::Rect {
                    x: 0.0,
                    y: top,
                    w,
                    h: ROW_H - 1.0,
                    color: css(mix(col.bg, col.accent, 0.16)),
                });
            }
            out.push(Prim::Rect {
                x: 0.0,
                y: top + ROW_H - 1.0,
                w,
                h: 1.0,
                color: css(mix(col.bg, col.line, 0.5)),
            });
            // 名字欄：名字（多位元後面寫位元數）左、游標值右
            let val = row.value.clone().unwrap_or_default();
            let vw = if val.is_empty() {
                0.0
            } else {
                m.measure(&val, &f).width + 8.0
            };
            let name = if row.width > 1 && !row.name.contains('[') {
                format!("{}[{}]", row.name, row.width)
            } else {
                row.name.clone()
            };
            let room = label_w(w) - 12.0 - vw;
            let name = if label_w(w) < LABEL_W {
                clip_path(m, &name, &f, room)
            } else {
                clip(m, &name, &f, room)
            };
            let base = top + ROW_H / 2.0 + FONT_PX * 0.35;
            out.push(text(name, 6.0, base, col.fg, TextAlign::Left));
            if !val.is_empty() {
                out.push(text(
                    val,
                    label_w(w) - 6.0,
                    base,
                    col.accent,
                    TextAlign::Right,
                ));
            }
            self.row_prims(row, top, w, c, m, &f, &mut out);
        }

        for (t, name) in self
            .marks
            .iter()
            .filter(|(t, _)| (self.t0..=self.t1).contains(t))
        {
            let x = self.x_at(*t, w);
            out.push(Prim::Rect {
                x: x - 0.5,
                y: 0.0,
                w: 1.0,
                h,
                color: css(c.z),
            });
            // 小旗：標籤貼線右邊，太靠右就貼左邊
            let fw = m.measure(name, &f).width + 8.0;
            let fx = if x + fw > w { x - fw } else { x };
            out.push(Prim::Rect {
                x: fx,
                y: 2.0,
                w: fw,
                h: AXIS_H - 6.0,
                color: css(c.z),
            });
            out.push(text(
                name.clone(),
                fx + 4.0,
                AXIS_H - 8.0,
                col.bg,
                TextAlign::Left,
            ));
        }
        if let (Some(a), Some(b)) = (inside(self.cursor), inside(self.cursor2)) {
            let (xa, xb) = (self.x_at(a.min(b), w), self.x_at(a.max(b), w));
            out.push(Prim::Rect {
                x: xa,
                y: AXIS_H,
                w: xb - xa,
                h: h - AXIS_H,
                color: "rgba(128, 128, 128, 0.15)".into(),
            });
            let d = match scale {
                Some(_) => format!("Δ {}", say(a.abs_diff(b))),
                None => format!("Δ {} {}", a.abs_diff(b), self.unit),
            };
            // 放不下就不寫；畫在實心小標籤上，不被陰影或波形蓋住
            let dw = m.measure(&d, &f).width + 10.0;
            if dw + 4.0 <= xb - xa {
                let cx = (xa + xb) / 2.0;
                out.push(Prim::Rect {
                    x: cx - dw / 2.0,
                    y: h - ROW_H / 2.0 - 8.0,
                    w: dw,
                    h: 16.0,
                    color: css(col.accent),
                });
                out.push(text(
                    d,
                    cx,
                    h - ROW_H / 2.0 + FONT_PX * 0.35,
                    col.bg,
                    TextAlign::Center,
                ));
            }
        }
        for (x, label, lx, lw) in tags {
            out.push(Prim::Rect {
                x: x - 0.5,
                y: 0.0,
                w: 1.0,
                h,
                color: css(col.fg),
            });
            out.push(Prim::Rect {
                x: lx,
                y: 2.0,
                w: lw,
                h: AXIS_H - 6.0,
                color: css(col.fg),
            });
            out.push(text(label, lx + 4.0, AXIS_H - 8.0, col.bg, TextAlign::Left));
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn row_prims(
        &self,
        row: &Row,
        top: f64,
        w: f64,
        c: &WaveColors,
        m: &dyn TextMeasurer,
        f: &str,
        out: &mut Vec<Prim>,
    ) {
        let col = &c.c;
        let (hi, lo, mid) = (top + PAD, top + ROW_H - PAD - 1.0, top + ROW_H / 2.0);
        // 1 位元的高低線連成一條，中間斷了（x、z、太密）就另起
        let mut line: Vec<PathOp> = vec![];
        let mut last: Option<(f64, f64)> = None; // 上一段結束的 (x, y)
        let flush = |line: &mut Vec<PathOp>, out: &mut Vec<Prim>| {
            if !line.is_empty() {
                out.push(stroke(std::mem::take(line), col.accent, 1.5));
            }
        };
        for s in &row.segs {
            if s.t1 < self.t0 || s.t0 > self.t1 {
                continue;
            }
            let (x0, x1) = (self.x_at(s.t0, w), self.x_at(s.t1, w));
            let sw = x1 - x0;
            // 窄到不到 1.5 像素的非 1 位元段一律當太密（core 該先切好，這裡是保險）
            let v = match &s.v {
                Val::Bus(_) | Val::Text(_) | Val::X | Val::Z if sw < 1.5 && row.width > 1 => {
                    &Val::Dense
                }
                v => v,
            };
            match v {
                Val::Bit(b) => {
                    let y = if *b == 0 { lo } else { hi };
                    match last {
                        Some((lx, ly)) if (lx - x0).abs() < 1.0 => {
                            if (ly - y).abs() > 0.1 {
                                line.push(PathOp::LineTo(x0, y));
                            }
                        }
                        _ => {
                            flush(&mut line, out);
                            line.push(PathOp::MoveTo(x0, y));
                        }
                    }
                    line.push(PathOp::LineTo(x1.max(x0 + 0.5), y));
                    last = Some((x1, y));
                    continue;
                }
                Val::X => {
                    out.push(Prim::Rect {
                        x: x0,
                        y: hi,
                        w: sw.max(1.0),
                        h: lo - hi,
                        color: css(mix(col.bg, c.x, 0.3)),
                    });
                    out.push(stroke(
                        vec![PathOp::MoveTo(x0, mid), PathOp::LineTo(x1, mid)],
                        c.x,
                        1.5,
                    ));
                }
                Val::Z => {
                    out.push(stroke(
                        vec![PathOp::MoveTo(x0, mid), PathOp::LineTo(x1, mid)],
                        c.z,
                        1.5,
                    ));
                }
                Val::Bus(s) | Val::Text(s) => {
                    let sl = SLANT.min(sw / 2.0);
                    out.push(stroke(
                        vec![
                            PathOp::MoveTo(x0, mid),
                            PathOp::LineTo(x0 + sl, hi),
                            PathOp::LineTo(x1 - sl, hi),
                            PathOp::LineTo(x1, mid),
                            PathOp::LineTo(x1 - sl, lo),
                            PathOp::LineTo(x0 + sl, lo),
                            PathOp::LineTo(x0, mid),
                        ],
                        col.accent,
                        1.0,
                    ));
                    // 放得下才寫，不縮、不切半個字。字在中線上，斜邊在那裡幾乎不佔寬；
                    // 留白抓寬了，手機直立看整段時一位數的值會整排不見
                    let fits = |s: &str| m.measure(s, f).width + 4.0 <= sw;
                    let short = match v {
                        Val::Bus(_) => no_leading_zeros(s),
                        _ => s,
                    };
                    if let Some(s) = [s.as_str(), short].into_iter().find(|s| fits(s)) {
                        out.push(text(
                            s.to_string(),
                            (x0 + x1) / 2.0,
                            mid + FONT_PX * 0.35,
                            col.fg,
                            TextAlign::Center,
                        ));
                    }
                }
                Val::Dense => {
                    out.push(Prim::Rect {
                        x: x0,
                        y: hi,
                        w: sw.max(1.0),
                        h: lo - hi,
                        color: css(mix(col.bg, col.accent, 0.35)),
                    });
                }
            }
            flush(&mut line, out);
            last = None;
        }
        flush(&mut line, out);
    }
}

#[cfg(test)]
mod tests {
    use qt_chart::render::text::FixedWidthMeasurer;

    use super::*;

    const C: WaveColors = WaveColors {
        c: Colors {
            bg: 0xffffff,
            fg: 0x111111,
            muted: 0x777777,
            line: 0xdddddd,
            accent: 0x884400,
        },
        x: 0xcc0000,
        z: 0xccaa00,
    };

    fn view(rows: Vec<Row>) -> WaveView {
        WaveView {
            t0: 0,
            t1: 1000,
            unit: "ns".into(),
            cursor: None,
            cursor2: None,
            sel: None,
            marks: vec![],
            rows,
        }
    }

    fn row(name: &str, width: u32, segs: Vec<Seg>) -> Row {
        Row {
            name: name.into(),
            width,
            value: None,
            segs,
        }
    }

    fn seg(t0: u64, t1: u64, v: Val) -> Seg {
        Seg { t0, t1, v }
    }

    fn texts(ps: &[Prim]) -> Vec<&str> {
        ps.iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn strokes<'a>(ps: &'a [Prim], color: &str) -> Vec<&'a Vec<PathOp>> {
        ps.iter()
            .filter_map(|p| match p {
                Prim::Stroke { path, color: c, .. } if c == color => Some(path),
                _ => None,
            })
            .collect()
    }

    // mutation：高低畫反、換邊沒畫垂直線、斷開的段還連在一起 → 紅
    #[test]
    fn bit_line_joins_levels() {
        let v = view(vec![row(
            "clk",
            1,
            vec![seg(0, 500, Val::Bit(0)), seg(500, 1000, Val::Bit(1))],
        )]);
        let ps = v.prims(1168.0, &C, &FixedWidthMeasurer);
        let s = strokes(&ps, "#884400");
        assert_eq!(s.len(), 1, "連續的高低一條線");
        let ys: Vec<f64> = s[0]
            .iter()
            .map(|op| match op {
                PathOp::MoveTo(_, y) | PathOp::LineTo(_, y) => *y,
                _ => unreachable!(),
            })
            .collect();
        assert!(ys[0] > ys[ys.len() - 1], "0 在下、1 在上");
        // 中間夾一段 x：線斷成兩條
        let v = view(vec![row(
            "a",
            1,
            vec![
                seg(0, 300, Val::Bit(1)),
                seg(300, 600, Val::X),
                seg(600, 1000, Val::Bit(0)),
            ],
        )]);
        let ps = v.prims(1168.0, &C, &FixedWidthMeasurer);
        assert_eq!(strokes(&ps, "#884400").len(), 2);
        assert_eq!(strokes(&ps, "#cc0000").len(), 1, "x 一條紅線");
    }

    // mutation：z 沒用黃色、匯流排值放不下還硬寫 → 紅
    #[test]
    fn bus_text_only_when_it_fits() {
        // 1000 單位 / 1000 像素寬：段 0–300 約 300px 放得下，300–310 約 10px 放不下
        let v = view(vec![
            row(
                "d",
                8,
                vec![
                    seg(0, 300, Val::Bus("a5".into())),
                    seg(300, 310, Val::Bus("ff".into())),
                    // 手機直立看 LFSR 整段的寬度：一位數在 15px 的格子要寫得出來
                    seg(310, 325, Val::Bus("c".into())),
                ],
            ),
            row("e", 1, vec![seg(0, 1000, Val::Z)]),
        ]);
        let ps = v.prims(LABEL_W + 1000.0, &C, &FixedWidthMeasurer);
        let t = texts(&ps);
        assert!(t.contains(&"a5") && !t.contains(&"ff"));
        assert!(t.contains(&"c"));
        // 32 位元的 9 是「00000009」：放不下就去掉前面的 0；全 0 留一位；翻譯、字串不動
        let v = view(vec![row(
            "want",
            32,
            vec![
                seg(0, 20, Val::Bus("00000009".into())),
                seg(20, 40, Val::Bus("00000000".into())),
                // 去掉 0 會變成「x0A」（波形裡 x 是未知）和「7」：放不下就不寫
                seg(40, 68, Val::Text("0x0A".into())),
                seg(68, 80, Val::Text("007".into())),
                seg(80, 300, Val::Bus("0000000A".into())),
            ],
        )]);
        let short = v.prims(LABEL_W + 1000.0, &C, &FixedWidthMeasurer);
        let s = texts(&short);
        assert!(s.contains(&"9") && s.contains(&"0"), "{s:?}");
        assert!(s.contains(&"0000000A"), "放得下的不改");
        assert!(
            !s.iter().any(|x| ["x0A", "7", "0x0A", "007"].contains(x)),
            "{s:?}"
        );
        assert_eq!(strokes(&ps, "#ccaa00").len(), 1);
        assert!(t.contains(&"d[8]"), "多位元名字後面寫位元數");
    }

    // mutation：太窄的匯流排沒改畫陰影、Dense 沒畫 → 紅
    #[test]
    fn dense_is_shaded() {
        let v = view(vec![row(
            "d",
            8,
            vec![
                seg(0, 500, Val::Dense),
                seg(500, 500, Val::Bus("1".into())),
                seg(500, 1000, Val::Bus("2".into())),
            ],
        )]);
        let ps = v.prims(LABEL_W + 100.0, &C, &FixedWidthMeasurer);
        let shade = css(mix(C.c.bg, C.c.accent, 0.35));
        let n = ps
            .iter()
            .filter(|p| matches!(p, Prim::Rect { color, .. } if *color == shade))
            .count();
        assert_eq!(n, 2, "Dense 和零寬的 Bus 各一塊");
    }

    // mutation：刻度間距亂跳、游標畫在畫面外、點擊對不回時間 → 紅
    #[test]
    fn axis_cursor_and_hit() {
        assert_eq!(tick_step(1000, 900.0), 100);
        assert_eq!(tick_step(7, 900.0), 1);
        assert_eq!(tick_step(1_000_000, 410.0), 200_000);
        let mut v = view(vec![row("a", 1, vec![seg(0, 1000, Val::Bit(1))])]);
        let w = LABEL_W + 1000.0;
        let ps = v.prims(w, &C, &FixedWidthMeasurer);
        assert!(texts(&ps).contains(&"500 ns"), "刻度自己帶單位");
        assert!(!texts(&ps).contains(&"ns"));
        // 100 ps 一格的檔：2000 寫成 200 ns，游標跟刻度同一種寫法
        let slow = WaveView {
            unit: "100 ps".into(),
            t1: 4000,
            cursor: Some(12050),
            ..v.clone()
        };
        let got = slow.prims(w, &C, &FixedWidthMeasurer);
        assert!(texts(&got).contains(&"200 ns"), "{:?}", texts(&got));
        assert!(!texts(&got).contains(&"2000"));
        // 游標標籤蓋到的刻度字整個不寫，不露半截
        let covered = WaveView {
            cursor: Some(2010),
            ..slow.clone()
        };
        let got = covered.prims(w, &C, &FixedWidthMeasurer);
        assert!(texts(&got).contains(&"201 ns"), "{:?}", texts(&got));
        assert!(!texts(&got).contains(&"200 ns"));
        // 不認得的單位照舊
        let raw = WaveView {
            unit: "拍".into(),
            ..v.clone()
        };
        let got = raw.prims(w, &C, &FixedWidthMeasurer);
        assert!(texts(&got).contains(&"拍") && texts(&got).contains(&"500"));
        v.cursor = Some(250);
        let ps = v.prims(w, &C, &FixedWidthMeasurer);
        assert!(ps.iter().any(|p| matches!(p, Prim::Rect { x, w: 1.0, .. } if (*x - (LABEL_W + 250.0 - 0.5)).abs() < 1e-6)));
        v.cursor = Some(5000);
        let n = v.prims(w, &C, &FixedWidthMeasurer).len();
        assert!(n < ps.len(), "游標在窗外就不畫");
        assert_eq!(v.time_at(w, LABEL_W + 250.0), Some(250));
        assert_eq!(v.time_at(w, 10.0), None);
        assert_eq!(v.row_at(AXIS_H + 3.0), Some(0));
        assert_eq!(v.row_at(2.0), None);
        assert_eq!(v.row_at(height(1) + 1.0), None);
    }

    // mutation：時間軸迴圈用 += 會在 t1 = u64::MAX 時繞回、無窮迴圈 → 逾時
    #[test]
    fn axis_near_u64_max_terminates() {
        let v = WaveView {
            t0: u64::MAX - 1000,
            t1: u64::MAX,
            unit: "ps".into(),
            cursor: Some(u64::MAX),
            cursor2: None,
            sel: None,
            marks: vec![],
            rows: vec![row(
                "a",
                1,
                vec![seg(u64::MAX - 1000, u64::MAX, Val::Bit(1))],
            )],
        };
        let ps = v.prims(LABEL_W + 900.0, &C, &FixedWidthMeasurer);
        assert!(!ps.is_empty());
        let v = WaveView {
            t0: 0,
            t1: u64::MAX,
            ..v
        };
        let _ = v.prims(LABEL_W + 900.0, &C, &FixedWidthMeasurer);
    }

    // mutation：選取列沒畫底、書籤畫到窗外或位置不照時間、名字沒寫 → 紅
    #[test]
    fn selected_row_and_marks() {
        let mut v = view(vec![row("a", 1, vec![]), row("b", 1, vec![])]);
        let w = LABEL_W + 1000.0;
        let base = v.prims(w, &C, &FixedWidthMeasurer).len();
        v.sel = Some(1);
        let ps = v.prims(w, &C, &FixedWidthMeasurer);
        let tint = css(mix(C.c.bg, C.c.accent, 0.16));
        assert!(ps.iter().any(
            |p| matches!(p, Prim::Rect { y, color, .. } if *color == tint && *y == AXIS_H + ROW_H)
        ));
        assert_eq!(ps.len(), base + 1);
        v.marks = vec![(250, "reset".into()), (5000, "late".into())];
        let ps = v.prims(w, &C, &FixedWidthMeasurer);
        assert!(texts(&ps).contains(&"reset") && !texts(&ps).contains(&"late"));
        let line = css(C.z);
        let xs: Vec<f64> = ps
            .iter()
            .filter_map(|p| match p {
                Prim::Rect {
                    x, w: 1.0, color, ..
                } if *color == line => Some(*x),
                _ => None,
            })
            .collect();
        assert_eq!(xs, vec![LABEL_W + 250.0 - 0.5]);
    }

    // mutation：時間差算錯、只有一條游標也畫差、放不下還硬寫 → 紅
    #[test]
    fn two_cursors_show_delta() {
        let mut v = view(vec![row("a", 1, vec![seg(0, 1000, Val::Bit(1))])]);
        let w = LABEL_W + 1000.0;
        v.cursor = Some(700);
        assert!(!texts(&v.prims(w, &C, &FixedWidthMeasurer))
            .iter()
            .any(|t| t.starts_with('Δ')));
        v.cursor2 = Some(200);
        let ps = v.prims(w, &C, &FixedWidthMeasurer);
        assert!(texts(&ps).contains(&"Δ 500 ns"));
        v.cursor2 = Some(699);
        assert!(
            !texts(&v.prims(w, &C, &FixedWidthMeasurer))
                .iter()
                .any(|t| t.starts_with('Δ')),
            "1 像素放不下"
        );
    }

    #[test]
    fn empty_and_tiny_widths_do_not_panic() {
        let v = WaveView {
            t0: 5,
            t1: 5,
            unit: String::new(),
            cursor: Some(5),
            cursor2: None,
            sel: None,
            marks: vec![],
            rows: vec![],
        };
        let _ = v.prims(10.0, &C, &FixedWidthMeasurer);
        let v = view(vec![row(
            "很長很長很長很長很長很長很長很長很長很長很長很長很長",
            1,
            vec![],
        )]);
        let _ = v.prims(LABEL_W - 50.0, &C, &FixedWidthMeasurer);
    }

    #[test]
    fn narrow_screen_shrinks_label_column() {
        assert_eq!(label_w(1200.0), LABEL_W);
        assert_eq!(label_w(NARROW_W), LABEL_W);
        assert!((label_w(328.0) - 98.4).abs() < 1e-9);
        assert_eq!(label_w(200.0), 84.0);
        // 拖出來的寬：照拖的，最多一半、不小於 84；沒拖過同上
        assert_eq!(fit_label(300, 1200.0), 300.0);
        assert_eq!(fit_label(900, 1200.0), 600.0);
        assert_eq!(fit_label(10, 1200.0), 84.0);
        assert_eq!(fit_label(300, 100.0), 84.0);
        assert_eq!(fit_label(0, 1200.0), LABEL_W);
        // 點選、畫面座標都跟著窄欄走：328 寬時圖區從 98.4 開始
        let v = WaveView {
            t0: 0,
            t1: 100,
            unit: "ns".into(),
            cursor: None,
            cursor2: None,
            sel: None,
            marks: vec![],
            rows: vec![],
        };
        assert_eq!(v.time_at(328.0, 90.0), None);
        assert_eq!(v.time_at(328.0, 98.5), Some(0));
        assert_eq!(v.time_at(328.0, 328.0), Some(100));
    }

    #[test]
    fn narrow_keeps_tail_of_hierarchical_name() {
        let m = FixedWidthMeasurer;
        let f = font();
        let full = m.measure("tb.dut.count", &f).width;
        let t = clip_path(&m, "tb.dut.count", &f, full - 1.0);
        assert!(t.ends_with("count") && t.starts_with('…'), "{t}");
        assert_eq!(clip_path(&m, "tb.dut.count", &f, full), "tb.dut.count");
        // 沒有點可丟：照舊從後面截
        assert!(clip_path(&m, "abcdefghij", &f, 30.0).ends_with('…'));
    }

    #[test]
    fn narrow_prims_use_tail_of_name() {
        let row = Row {
            name: "tb.top.dut.counter_reg".into(),
            width: 1,
            value: None,
            segs: vec![],
        };
        let v = WaveView {
            t0: 0,
            t1: 100,
            unit: "ns".into(),
            cursor: None,
            cursor2: None,
            sel: None,
            marks: vec![],
            rows: vec![row],
        };
        let names = |w: f64| -> Vec<String> {
            v.prims(w, &C, &FixedWidthMeasurer)
                .into_iter()
                .filter_map(|p| match p {
                    Prim::Text { text, x: 6.0, .. } => Some(text),
                    _ => None,
                })
                .collect()
        };
        assert!(names(328.0)
            .iter()
            .any(|t| t.starts_with('…') && t.ends_with("counter_reg")));
        assert!(names(900.0).iter().any(|t| t == "tb.top.dut.counter_reg"));
    }
}
