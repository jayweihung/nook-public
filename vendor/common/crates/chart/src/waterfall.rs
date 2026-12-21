//! 指數貢獻瀑布圖（網站沒有這張，畫法在這裡定）：昨收一根實心中性色 → 每個類股一根接在前一根的頂端（漲紅跌綠），
//! 照 |點數| 大到小 → 放不下的併成「其他 M 類」→ 現價一根實心中性色。柱子上標點數，軸下標類股名，右邊是價格軸。
//!
//! 座標都是 CSS 像素，原點在整張圖左上角。價格軸不從 0 起（指數兩萬多、貢獻幾十點），昨收、現價兩根從圖區底部畫起。
//! 類股加總不一定剛好等於現價減昨收（後端四捨五入），最後一根照實際現價畫，連接線照類股累計畫。
use crate::heatmap::hover_box;
use crate::helpers::js::to_fixed;
use crate::model::price_tick_span_calculator::PriceTickSpanCalculator;
use crate::render::text::{make_font, TextMeasurer};
use crate::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};
use crate::sankey::ContribSector;

/// 跟熱力圖、sankey 同一套字（plotly 預設字型）
const FONT_FAMILY: &str = "\"Open Sans\", verdana, arial, sans-serif";
/// 一根柱子至少要的寬度（含間隔），決定放幾個類股
const MIN_SLOT: f64 = 64.0;
/// 類股最少、最多放幾根（不含昨收、其他、現價）
const MIN_SECTORS: usize = 3;
const MAX_SECTORS: usize = 12;
/// 柱寬佔一格的比例
const BAR_RATIO: f64 = 0.62;
/// 右邊價格軸寬、左右上下留白
const AXIS_W: f64 = 56.0;
const PAD_L: f64 = 8.0;
/// 上面留給最高那根的數字，下面留給類股名
const PAD_T: f64 = 20.0;
const PAD_B: f64 = 22.0;
/// 數值範圍上下各多留幾成
const RANGE_PAD: f64 = 0.08;
/// 價格刻度至少隔幾 px
const TICK_GAP: f64 = 30.0;

#[derive(Clone, Debug)]
pub struct WaterfallOptions {
    pub width: f64,
    pub height: f64,
    pub up_color: String,
    pub down_color: String,
    /// 昨收、現價的實心中性色
    pub total_color: String,
    /// 柱子上的數字
    pub text_color: String,
    /// 類股名、價格刻度
    pub axis_color: String,
    pub grid_color: String,
    /// 柱子之間的虛線
    pub connector_color: String,
    pub font_size: f64,
}

impl WaterfallOptions {
    /// 網站的顏色：useChartTheme 漲跌、usePlotlyTheme 的 annotationColor／fontColor／gridColor
    pub fn quarktech(dark: bool) -> Self {
        Self {
            width: 0.0,
            height: 0.0,
            up_color: "#ef5350".into(),
            down_color: "#26a69a".into(),
            total_color: if dark { "#71717a" } else { "#a1a1aa" }.into(),
            text_color: if dark { "#e4e4e7" } else { "#3f3f46" }.into(),
            axis_color: if dark { "#a1a1aa" } else { "#71717a" }.into(),
            grid_color: if dark {
                "rgba(255,255,255,0.04)"
            } else {
                "rgba(0,0,0,0.03)"
            }
            .into(),
            connector_color: if dark {
                "rgba(255,255,255,0.3)"
            } else {
                "rgba(0,0,0,0.3)"
            }
            .into(),
            font_size: 11.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WaterfallBar {
    /// 軸下的字：「昨收」、類股名、「其他 M 類」、「現價」
    pub label: String,
    /// 類股那根的類股名（點了換成分股用）；昨收、其他、現價 None
    pub sector: Option<String>,
    /// 這根從哪個指數值到哪個；昨收、現價兩個一樣
    pub start: f64,
    pub end: f64,
    /// 類股、其他：貢獻點數；昨收、現價：指數
    pub value: f64,
    pub total: bool,
}

pub struct Waterfall {
    pub options: WaterfallOptions,
    pub bars: Vec<WaterfallBar>,
}

fn fmt_points(p: f64, dec: usize) -> String {
    format!("{}{}", if p >= 0.0 { "+" } else { "" }, num(p, dec))
}

/// to_fixed 加千分位（41540.04 → 41,540.04）
fn num(v: f64, dec: usize) -> String {
    let s = to_fixed(v, dec);
    let (sign, rest) = s.strip_prefix('-').map_or(("", s.as_str()), |r| ("-", r));
    let (int, frac) = rest
        .split_once('.')
        .map_or((rest, None), |(i, f)| (i, Some(f)));
    let mut out = String::new();
    for (k, c) in int.chars().enumerate() {
        if k > 0 && (int.len() - k) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    format!(
        "{sign}{out}{}",
        frac.map_or(String::new(), |f| format!(".{f}"))
    )
}

/// shortcut: 字寬用估的（中文 1 字＝字級、其他 0.6 字級），render 不拿 TextMeasurer；字型差很多時再改成量
pub(crate) fn est_width(s: &str, fs: f64) -> f64 {
    s.chars()
        .map(|c| if c.is_ascii() { fs * 0.6 } else { fs })
        .sum()
}

/// 放進 max 寬：太長就截掉尾巴加「…」
fn fit_text(s: &str, fs: f64, max: f64) -> String {
    if est_width(s, fs) <= max {
        return s.into();
    }
    let mut out = String::new();
    for c in s.chars() {
        if est_width(&out, fs) + est_width(&c.to_string(), fs) + fs > max {
            break;
        }
        out.push(c);
    }
    out + "…"
}

impl Waterfall {
    /// 指數貢獻：`prev` 昨收（index.price - index.change）、`now` 現價。類股照 |點數| 大到小，放得下幾根看寬度
    /// （一根至少 MIN_SLOT px，3–12 個類股）；剩下超過一個就併成「其他 M 類」，只剩一個就直接畫。
    pub fn contribution(
        dark: bool,
        width: f64,
        height: f64,
        sectors: &[ContribSector],
        prev: f64,
        now: f64,
    ) -> Self {
        let mut options = WaterfallOptions::quarktech(dark);
        options.width = width;
        options.height = height;
        let fit = (((width - PAD_L - AXIS_W) / MIN_SLOT).floor() as usize)
            .saturating_sub(3)
            .clamp(MIN_SECTORS, MAX_SECTORS);
        let mut sorted: Vec<&ContribSector> = sectors.iter().collect();
        sorted.sort_by(|a, b| b.points.abs().total_cmp(&a.points.abs()));
        let shown = if sorted.len() <= fit + 1 {
            sorted.len()
        } else {
            fit
        };
        let total = |label: &str, v: f64| WaterfallBar {
            label: label.into(),
            sector: None,
            start: v,
            end: v,
            value: v,
            total: true,
        };
        let mut bars = vec![total("昨收", prev)];
        let mut level = prev;
        let mut delta = |label: String, sector: Option<String>, p: f64| {
            let b = WaterfallBar {
                label,
                sector,
                start: level,
                end: level + p,
                value: p,
                total: false,
            };
            level += p;
            b
        };
        for s in &sorted[..shown] {
            bars.push(delta(
                s.industry.clone(),
                Some(s.industry.clone()),
                s.points,
            ));
        }
        let rest = &sorted[shown..];
        if !rest.is_empty() {
            let p = rest.iter().map(|s| s.points).sum();
            bars.push(delta(format!("其他 {} 類", rest.len()), None, p));
        }
        bars.push(total("現價", now));
        Self { options, bars }
    }

    /// 圖區（左、上、右、下）；類股名要折兩行時下面多留一行
    fn plot(&self) -> (f64, f64, f64, f64) {
        let o = &self.options;
        let extra = if self.wraps() { o.font_size * 1.2 } else { 0.0 };
        (PAD_L, PAD_T, o.width - AXIS_W, o.height - PAD_B - extra)
    }

    /// 一格放得下的字寬（左右各留 1px）
    fn text_room(&self) -> f64 {
        let w = (self.options.width - AXIS_W - PAD_L) / self.bars.len().max(1) as f64;
        w - 2.0
    }

    /// 有類股名一行放不下
    fn wraps(&self) -> bool {
        let fs = self.options.font_size;
        self.bars
            .iter()
            .any(|b| est_width(&b.label, fs) > self.text_room())
    }

    /// 軸下的名字：放得下一行；不然對半折兩行；對半還放不下，第一行放滿、剩下的放第二行，只截第二行的尾巴加「…」
    fn label_lines(&self, label: &str) -> Vec<String> {
        let (fs, room) = (self.options.font_size, self.text_room());
        if est_width(label, fs) <= room {
            return vec![label.into()];
        }
        // 有空白的（「其他 29 類」）兩段都放得下就在空白折，數字不拆開
        if let Some((a, b)) = label.split_once(' ') {
            if est_width(a, fs) <= room && est_width(b.trim(), fs) <= room {
                return vec![a.into(), b.trim().into()];
            }
        }
        let chars: Vec<char> = label.chars().collect();
        let part = |a: &[char]| a.iter().collect::<String>().trim().to_string();
        let fits = |n: usize| est_width(&part(&chars[..n]), fs) <= room;
        let half = chars.len().div_ceil(2);
        let n = if fits(half) && est_width(&part(&chars[half..]), fs) <= room {
            half
        } else {
            (1..chars.len()).rev().find(|&n| fits(n)).unwrap_or(1)
        };
        vec![part(&chars[..n]), fit_text(&part(&chars[n..]), fs, room)]
    }

    /// 柱子上的數字：放不下就不要小數
    fn value_text(&self, bar: &WaterfallBar) -> String {
        let s = |dec| {
            if bar.total {
                num(bar.value, dec)
            } else {
                fmt_points(bar.value, dec)
            }
        };
        let full = s(2);
        if est_width(&full, self.options.font_size) <= self.text_room() {
            full
        } else {
            s(0)
        }
    }

    /// 數值範圍（上下各留 RANGE_PAD），至少 1 點
    fn range(&self) -> (f64, f64) {
        let (lo, hi) = self
            .bars
            .iter()
            .flat_map(|b| [b.start, b.end])
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
                (lo.min(v), hi.max(v))
            });
        let span = (hi - lo).max(1.0);
        (lo - span * RANGE_PAD, hi + span * RANGE_PAD)
    }

    fn y_of(&self, v: f64) -> f64 {
        let (_, t, _, b) = self.plot();
        let (lo, hi) = self.range();
        b - (v - lo) / (hi - lo) * (b - t)
    }

    /// 第 i 根所在那一格的左緣、格寬
    fn slot(&self, i: usize) -> (f64, f64) {
        let (l, _, r, _) = self.plot();
        let w = (r - l) / self.bars.len().max(1) as f64;
        (l + w * i as f64, w)
    }

    /// 第 i 根柱子的矩形 (x, y, w, h)：至少 1px 高；昨收、現價從圖區底部起
    fn bar_rect(&self, i: usize) -> (f64, f64, f64, f64) {
        let b = &self.bars[i];
        let (sx, sw) = self.slot(i);
        let w = (sw * BAR_RATIO).round().max(3.0);
        let x = (sx + (sw - w) / 2.0).round();
        let (y0, y1) = if b.total {
            (self.y_of(b.end), self.plot().3)
        } else {
            let (a, c) = (self.y_of(b.start), self.y_of(b.end));
            (a.min(c), a.max(c))
        };
        (x, y0, w, (y1 - y0).max(1.0))
    }

    /// 價格刻度（照 lightweight-charts 價格軸挑間距，間隔至少 TICK_GAP px）
    fn ticks(&self) -> Vec<f64> {
        let (_, t, _, b) = self.plot();
        let (lo, hi) = self.range();
        if b <= t {
            return Vec::new();
        }
        let max_span = (hi - lo) * TICK_GAP / (b - t);
        let span = [[2.0, 2.5, 2.0], [2.0, 2.0, 2.5], [2.5, 2.0, 2.0]]
            .into_iter()
            .map(|d| PriceTickSpanCalculator::new(100.0, d).tick_span(hi, lo, max_span))
            .fold(f64::INFINITY, f64::min);
        if !span.is_finite() || span <= 0.0 {
            return Vec::new();
        }
        let mut v = (lo / span).ceil() * span;
        let mut out = Vec::new();
        while v <= hi {
            out.push(v);
            v += span;
        }
        out
    }

    /// 整張圖：格線和價格刻度 → 柱子間的虛線 → 柱子 → 柱子上的數字 → 軸下的名字
    pub fn render(&self) -> Vec<Prim> {
        let o = &self.options;
        let (l, _, r, b) = self.plot();
        let font = make_font(o.font_size, FONT_FAMILY, None);
        let text = |s: String, x: f64, y: f64, color: &str, align, baseline| Prim::Text {
            text: s,
            x,
            y,
            font: font.clone(),
            color: color.into(),
            align,
            baseline,
        };
        let line = |x0: f64, x1: f64, y: f64, color: &str, dash: Vec<f64>| Prim::Stroke {
            path: vec![PathOp::MoveTo(x0, y), PathOp::LineTo(x1, y)],
            color: color.into(),
            width: 1.0,
            dash,
            cap: LineCap::Butt,
        };
        let mut out = Vec::new();
        let ticks = self.ticks();
        // 刻度間距 ≥ 1 點就印整數
        let dec = if ticks.len() > 1 && ticks[1] - ticks[0] < 1.0 {
            2
        } else {
            0
        };
        for &v in &ticks {
            let y = self.y_of(v).round() + 0.5;
            out.push(line(l, r, y, &o.grid_color, Vec::new()));
            out.push(text(
                num(v, dec),
                r + 6.0,
                y,
                &o.axis_color,
                TextAlign::Start,
                TextBaseline::Middle,
            ));
        }
        for i in 0..self.bars.len().saturating_sub(1) {
            let (x, _, w, _) = self.bar_rect(i);
            let (nx, ..) = self.bar_rect(i + 1);
            let y = self.y_of(self.bars[i].end).round() + 0.5;
            out.push(line(x + w, nx, y, &o.connector_color, vec![2.0, 2.0]));
        }
        for (i, bar) in self.bars.iter().enumerate() {
            let (x, y, w, h) = self.bar_rect(i);
            let color = if bar.total {
                &o.total_color
            } else if bar.value >= 0.0 {
                &o.up_color
            } else {
                &o.down_color
            };
            out.push(Prim::Rect {
                x,
                y,
                w,
                h,
                color: color.clone(),
            });
        }
        for (i, bar) in self.bars.iter().enumerate() {
            let (x, y, w, _) = self.bar_rect(i);
            out.push(text(
                self.value_text(bar),
                x + w / 2.0,
                y - 4.0,
                &o.text_color,
                TextAlign::Center,
                TextBaseline::Alphabetic,
            ));
            for (k, line) in self.label_lines(&bar.label).into_iter().enumerate() {
                out.push(text(
                    line,
                    x + w / 2.0,
                    b + 6.0 + o.font_size / 2.0 + k as f64 * o.font_size * 1.2,
                    &o.axis_color,
                    TextAlign::Center,
                    TextBaseline::Middle,
                ));
            }
        }
        out
    }

    /// 游標下是哪一根（`bars` 的索引）：圖區左右之間、整張圖上下之間，看在哪一格（整格都算，細柱子也好點）
    pub fn hit(&self, x: f64, y: f64) -> Option<usize> {
        let (l, _, r, _) = self.plot();
        if x < l || x >= r || y < 0.0 || y > self.options.height || self.bars.is_empty() {
            return None;
        }
        let (_, w) = self.slot(0);
        Some((((x - l) / w) as usize).min(self.bars.len() - 1))
    }

    /// 第 i 根的提示框（樣式同熱力圖，指著柱子頂端）：類股、其他是 名稱／貢獻 ±x 點／指數；昨收是 名稱／指數；
    /// 現價多一行漲跌
    pub fn hover(&self, m: &dyn TextMeasurer, i: usize) -> Vec<Prim> {
        let Some(bar) = self.bars.get(i) else {
            return Vec::new();
        };
        let mut lines = vec![bar.label.clone()];
        if bar.total {
            lines.push(num(bar.value, 2));
            if i > 0 {
                lines.push(format!(
                    "漲跌 {}",
                    fmt_points(bar.value - self.bars[0].value, 2)
                ));
            }
        } else {
            lines.push(format!("貢獻 {} 點", fmt_points(bar.value, 2)));
            lines.push(format!("指數 {}", num(bar.end, 2)));
        }
        let (x, y, w, _) = self.bar_rect(i);
        let o = &self.options;
        hover_box(m, &lines, x, x + w, y, o.width, o.height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::text::FixedWidthMeasurer;

    #[test]
    fn numbers_get_thousands_separators() {
        assert_eq!(num(41540.04, 2), "41,540.04");
        assert_eq!(num(-1234.5, 1), "-1,234.5");
        assert_eq!(num(999.0, 0), "999");
        assert_eq!(fmt_points(1234.0, 0), "+1,234");
    }

    fn sec(industry: &str, points: f64) -> ContribSector {
        ContribSector {
            industry: industry.into(),
            points,
            count: 1,
        }
    }

    fn market() -> Vec<ContribSector> {
        vec![
            sec("金融", -12.4),
            sec("半導體", 80.0),
            sec("航運", 0.5),
            sec("電子零組件", 14.0),
            sec("塑膠", -5.5),
            sec("鋼鐵", 0.25),
        ]
    }

    #[test]
    fn bars_sorted_and_rest_merged() {
        // 寬 360：(360-8-56)/64 = 4 格 → 4-3 = 1，夾到最少 3 個類股；剩 3 個併成其他
        let wf = Waterfall::contribution(true, 360.0, 300.0, &market(), 20000.0, 20076.0);
        let got: Vec<(&str, f64, f64, f64)> = wf
            .bars
            .iter()
            .map(|b| (b.label.as_str(), b.start, b.end, b.value))
            .collect();
        let want = [
            ("昨收", 20000.0, 20000.0, 20000.0),
            ("半導體", 20000.0, 20080.0, 80.0),
            ("電子零組件", 20080.0, 20094.0, 14.0),
            ("金融", 20094.0, 20081.6, -12.4),
            ("其他 3 類", 20081.6, 20081.6 - 4.75, -4.75),
            ("現價", 20076.0, 20076.0, 20076.0),
        ];
        assert_eq!(got.len(), want.len());
        for (g, w) in got.iter().zip(want) {
            assert_eq!(g.0, w.0);
            for (a, b) in [(g.1, w.1), (g.2, w.2), (g.3, w.3)] {
                assert!((a - b).abs() < 1e-9, "{g:?} != {w:?}");
            }
        }
        assert_eq!(wf.bars[1].sector.as_deref(), Some("半導體"));
        assert_eq!(wf.bars[4].sector, None);
        // 寬 950：(950-64)/64 = 13 格 → 10 個類股，6 個全放、沒有其他
        let wide = Waterfall::contribution(true, 950.0, 300.0, &market(), 20000.0, 20076.0);
        assert_eq!(wide.bars.len(), 8);
        assert!(wide.bars.iter().all(|b| !b.label.starts_with("其他")));
        // 只剩一個放不下：直接畫，不併（寬 360 放 3 個，給 4 個）
        let four = Waterfall::contribution(true, 360.0, 300.0, &market()[..4], 20000.0, 20076.0);
        assert_eq!(four.bars.len(), 6);
        assert_eq!(four.bars[4].label, "航運");
        // 寬 600：(600-64)/64 = 8 格 → 5 個類股，8 個類股剩 3 個併成其他
        let mut eight = market();
        eight.extend([sec("食品", 0.3), sec("光電", -0.2)]);
        let mid = Waterfall::contribution(true, 600.0, 300.0, &eight, 20000.0, 20076.0);
        assert_eq!(mid.bars.len(), 8);
        assert_eq!(mid.bars[6].label, "其他 3 類");
    }

    #[test]
    fn geometry_hit_and_hover() {
        // 寬 360：圖區 x 8..304，6 根 → 一格 296/6 ≈ 49.33；高 300：類股名要折兩行，圖區 y 20..264.8（下面多 13.2）
        let wf = Waterfall::contribution(true, 360.0, 300.0, &market(), 20000.0, 20076.0);
        // 範圍 20000..20094 上下各多 8%（7.52）：19992.48..20101.52
        let y = |v: f64| 264.8 - (v - 19992.48) / 109.04 * 244.8;
        let (x, y0, w, h) = wf.bar_rect(1);
        // 柱寬 round(49.33×0.62) = 31，置中在格子中間 8 + 49.33×1.5 = 82（取整數，差不到 0.5）
        assert_eq!(w, 31.0);
        assert!((x + w / 2.0 - 82.0).abs() <= 0.5);
        assert!((y0 - y(20080.0)).abs() < 1e-9 && (y0 + h - y(20000.0)).abs() < 1e-9);
        // 昨收從圖區底部起
        let (_, t0, _, h0) = wf.bar_rect(0);
        assert!((t0 + h0 - 264.8).abs() < 1e-9 && (t0 - y(20000.0)).abs() < 1e-9);
        // 下跌那根：上緣是起點
        let (_, t3, _, _) = wf.bar_rect(3);
        assert!((t3 - y(20094.0)).abs() < 1e-9);
        assert_eq!(wf.hit(60.0, 100.0), Some(1));
        assert_eq!(wf.hit(7.0, 100.0), None);
        assert_eq!(wf.hit(303.0, 100.0), Some(5));
        assert_eq!(wf.hit(310.0, 100.0), None);
        let texts: Vec<String> = wf
            .hover(&FixedWidthMeasurer, 3)
            .into_iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["金融", "貢獻 -12.40 點", "指數 20,081.60"]);
        let last: Vec<String> = wf
            .hover(&FixedWidthMeasurer, 5)
            .into_iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(last, ["現價", "20,076.00", "漲跌 +76.00"]);
    }

    #[test]
    fn render_labels_and_colors() {
        let wf = Waterfall::contribution(false, 360.0, 300.0, &market(), 20000.0, 20076.0);
        let prims = wf.render();
        let rects: Vec<&str> = prims
            .iter()
            .filter_map(|p| match p {
                Prim::Rect { color, .. } => Some(color.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            rects,
            ["#a1a1aa", "#ef5350", "#ef5350", "#26a69a", "#26a69a", "#a1a1aa"]
        );
        let texts: Vec<&str> = prims
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        // 刻度：範圍 109 點、高 244.8px、至少隔 30px → 間距 ≥ 13.4 → 20 點
        assert_eq!(
            &texts[..5],
            ["20,000", "20,020", "20,040", "20,060", "20,080"]
        );
        assert_eq!(
            &texts[6..],
            // 一格約 47px（字級 11 估：中文 11、其他 6.6）：「20,000.00」59 不要小數，「電子零組件」55 折兩行
            [
                "20,000",
                "昨收",
                "+80.00",
                "半導體",
                "+14.00",
                "電子零",
                "組件",
                "-12.40",
                "金融",
                "-4.75",
                "其他",
                "3 類",
                "20,076",
                "現價"
            ]
        );
        // 寬 950 一格 126px：都一行、有小數
        let wide = Waterfall::contribution(false, 950.0, 300.0, &market(), 20000.0, 20076.0);
        let wide_texts: Vec<String> = wide
            .render()
            .into_iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        assert!(wide_texts.iter().any(|t| t == "電子零組件"));
        assert!(wide_texts.iter().any(|t| t == "20,000.00"));
        // 很窄（寬 200 一格約 22px）：一行兩個字都放不下就截掉加「…」
        let narrow = Waterfall::contribution(false, 200.0, 300.0, &market(), 20000.0, 20076.0);
        assert_eq!(narrow.label_lines("電子零組件"), ["電", "…"]);
        // 對半放不下（一格約 47px 放 4 個中文字）：第一行放滿，第二行接著放、只截尾巴，中間的字不能不見
        assert_eq!(
            wf.label_lines("電腦及週邊設備業者"),
            ["電腦及週", "邊設備…"]
        );
        assert_eq!(narrow.label_lines("金融"), ["金", "融"]);
        // 「其他 29 類」在空白折，不折成「其他 2」「9 類」
        assert_eq!(wf.label_lines("其他 29 類"), ["其他", "29 類"]);
        // 5 條虛線接在每根的終點：半導體那根（20000→20080）的在 20080 的高度
        let dashes: Vec<f64> = prims
            .iter()
            .filter_map(|p| match p {
                Prim::Stroke { dash, path, .. } if !dash.is_empty() => match path[0] {
                    PathOp::MoveTo(_, y) => Some(y),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        assert_eq!(dashes.len(), 5);
        assert_eq!(dashes[1], wf.y_of(20080.0).round() + 0.5);
    }
}
