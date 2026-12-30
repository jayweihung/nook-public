//! 類股輪動象限圖（RRG）：照網站 `components/charts/sector/SectorRrgChart.tsx`（自畫 SVG）。橫軸相對強弱、縱軸相對動能，
//! 都以 100 為中線切四個象限；每類一條最近幾天的尾巴，最後一點是最新一天。強弱、動能、象限由後端算好給，這裡只畫。
//!
//! 座標都是 CSS 像素，原點在整張圖左上角。網站轉 90 度的縱軸標題（「RS-Momentum 相對動能 →」）Prim 畫不了旋轉的字，
//! App 可開 `vertical_title` 改成貼左緣逐字直排「↑相對動能」。
use crate::helpers::color::{parse_color, readable};
use crate::helpers::js::to_fixed;
use crate::render::text::{make_font, measure_text, TextMeasurer};
use crate::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};
use std::f64::consts::PI;

const SANS: &str = "\"Inter Variable\", system-ui, sans-serif";
const MONO: &str = "\"JetBrains Mono Variable\", \"Roboto Mono Variable\", monospace";
/// 圖區四邊留白（左、右、上、下）
const M_L: f64 = 40.0;
const M_R: f64 = 12.0;
const M_T: f64 = 12.0;
const M_B: f64 = 32.0;
/// 提示框：寬度上限（網站夾左邊用 寬−224）、字 12px、行高 16、內距左右 8 上下 4、框線 1
const TIP_MAX_W: f64 = 224.0;
const TIP_FONT: f64 = 12.0;
const TIP_LINE: f64 = 16.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quadrant {
    Leading,
    Weakening,
    Lagging,
    Improving,
}

impl Quadrant {
    pub fn label(self) -> &'static str {
        match self {
            Quadrant::Leading => "領先",
            Quadrant::Weakening => "轉弱",
            Quadrant::Lagging => "落後",
            Quadrant::Improving => "改善",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RrgPoint {
    /// YYYY-MM-DD
    pub date: String,
    pub ratio: f64,
    pub momentum: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RrgSeries {
    /// 類股名（「半導體類指數」，畫的時候去掉「類指數」）
    pub name: String,
    /// 舊到新，最後一點＝最新一天；不能是空的
    pub tail: Vec<RrgPoint>,
    pub quadrant: Quadrant,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RrgOptions {
    pub width: f64,
    pub height: f64,
    /// 象限底色：領先、轉弱、落後、改善（網站 up/10、warning/10、down/10、foreground/5）
    pub quad_fill: [String; 4],
    pub foreground: String,
    pub muted: String,
    /// 尾巴線（muted-foreground/60）
    pub tail_line: String,
    /// 中線（border-visible）
    pub axis: String,
    /// 最新點的外框（surface-1）；提示框底色用它的 95%
    pub surface: String,
    /// 提示框框線（border-ghost）
    pub tip_border: String,
    /// App 版（網站沒有）：只畫 `render(hover)` 那類的尾巴、其他只留點；軸範圍照最新點，尾巴最多撐大五成（超出的貼邊）；
    /// 名字從最突出（離 100,100 最遠）的開始標（有上限時先每個象限各一個），疊到就省略，右邊放不下改標左邊
    pub focus: bool,
    /// focus 時最多標幾個名字（選中的那類另外一定標）；None 不限（小視窗給 Some(8)）
    pub label_limit: Option<usize>,
    /// 刻度、軸名、類股名的字級（網站 10px；App 設 11 讓最小字不低於 11px）
    pub font_size: f64,
    /// App 用（預設 false）：貼左緣逐字直排縱軸標題「↑相對動能」。網站是轉 90 度的「RS-Momentum 相對動能 →」，
    /// Prim 畫不了旋轉的字，所以跟網站對照時關著
    pub vertical_title: bool,
}

impl RrgOptions {
    /// 網站 index.css 的 :root（淺色）和 .dark；高度照網站：寬×0.6，夾在 300～440
    pub fn quarktech(dark: bool, width: f64) -> Self {
        let (up, warning, down, fg, muted, axis, surface, ghost) = if dark {
            (
                "239, 83, 80",
                "245, 158, 11",
                "38, 166, 154",
                "250, 250, 250",
                "135, 135, 135",
                "rgba(255, 255, 255, 0.15)",
                "15, 15, 17",
                "rgba(255, 255, 255, 0.04)",
            )
        } else {
            (
                "220, 38, 38",
                "217, 119, 6",
                "22, 163, 74",
                "9, 9, 11",
                "113, 113, 122",
                "rgba(0, 0, 0, 0.13)",
                "255, 255, 255",
                "rgba(0, 0, 0, 0.03)",
            )
        };
        Self {
            width,
            height: (width * 0.6).clamp(300.0, 440.0).round(),
            quad_fill: [
                format!("rgba({up}, 0.1)"),
                format!("rgba({warning}, 0.1)"),
                format!("rgba({down}, 0.1)"),
                format!("rgba({fg}, 0.05)"),
            ],
            foreground: format!("rgb({fg})"),
            muted: format!("rgb({muted})"),
            tail_line: format!("rgba({muted}, 0.6)"),
            axis: axis.into(),
            surface: format!("rgb({surface})"),
            tip_border: ghost.into(),
            focus: false,
            label_limit: None,
            font_size: 10.0,
            vertical_title: false,
        }
    }
}

pub struct Rrg {
    pub options: RrgOptions,
    pub series: Vec<RrgSeries>,
}

/// 「rgb(a, b, c)」或「rgba(a, b, c, o)」乘上不透明度
fn fade(c: &str, k: f64) -> String {
    if k == 1.0 {
        return c.into();
    }
    let inner = c
        .split_once('(')
        .and_then(|(_, r)| r.strip_suffix(')'))
        .unwrap_or("");
    let p: Vec<&str> = inner.split(',').map(str::trim).collect();
    let o: f64 = p.get(3).and_then(|s| s.parse().ok()).unwrap_or(1.0);
    format!("rgba({}, {}, {}, {})", p[0], p[1], p[2], o * k)
}

fn short_name(s: &str) -> String {
    s.replace("類指數", "")
}

fn circle(x: f64, y: f64, r: f64) -> Vec<PathOp> {
    vec![PathOp::Arc(x, y, r, 0.0, 2.0 * PI, false)]
}

fn text(s: String, x: f64, y: f64, font: String, color: &str, align: TextAlign) -> Prim {
    Prim::Text {
        text: s,
        x,
        y,
        font,
        color: color.into(),
        align,
        baseline: TextBaseline::Alphabetic,
    }
}

impl Rrg {
    /// 以 100 為中心對稱、涵蓋所有尾巴點再留 10%，最少 ±1（網站 axisSpan）；focus 時尾巴最多撐到最新點範圍的 1.5 倍
    fn span(&self, f: fn(&RrgPoint) -> f64) -> f64 {
        let far = |pts: &mut dyn Iterator<Item = &RrgPoint>| {
            pts.map(|p| (f(p) - 100.0).abs()).fold(0.0, f64::max)
        };
        let mut m = far(&mut self.series.iter().flat_map(|s| &s.tail));
        if self.options.focus {
            m = m.min(1.5 * far(&mut self.series.iter().filter_map(|s| s.tail.last())));
        }
        (m * 1.1).max(1.0)
    }

    fn plot(&self) -> (f64, f64) {
        let o = &self.options;
        ((o.width - M_L - M_R).max(0.0), o.height - M_T - M_B)
    }

    /// (強弱, 動能) → 像素
    fn xy(&self) -> impl Fn(f64, f64) -> (f64, f64) {
        let (pw, ph) = self.plot();
        let (xs, ys) = (self.span(|p| p.ratio), self.span(|p| p.momentum));
        let clamp = self.options.focus;
        move |r, m| {
            let (r, m) = if clamp {
                (
                    r.clamp(100.0 - xs, 100.0 + xs),
                    m.clamp(100.0 - ys, 100.0 + ys),
                )
            } else {
                (r, m)
            };
            (
                M_L + (r - (100.0 - xs)) / (2.0 * xs) * pw,
                M_T + (1.0 - (m - (100.0 - ys)) / (2.0 * ys)) * ph,
            )
        }
    }

    fn last_xy(&self, i: usize) -> (f64, f64) {
        let p = self.series[i].tail.last().expect("尾巴不能是空的");
        self.xy()(p.ratio, p.momentum)
    }

    /// 整張圖；`hover` 是游標停的那類（`series` 的索引）：它畫在最上面、線粗、名稱加粗，其他類變淡
    pub fn render(&self, hover: Option<usize>) -> Vec<Prim> {
        let o = &self.options;
        let (pw, ph) = self.plot();
        let (xs, ys) = (self.span(|p| p.ratio), self.span(|p| p.momentum));
        let xy = self.xy();
        let (cx, cy) = xy(100.0, 100.0);
        let font = |size: f64, fam: &str, w: Option<&str>| make_font(size, fam, w);
        let mut out = Vec::new();

        // 象限：改善（左上）、領先（右上）、落後（左下）、轉弱（右下）
        let quads = [
            (
                3,
                M_L,
                M_T,
                cx - M_L,
                cy - M_T,
                M_L + 6.0,
                M_T + 14.0,
                TextAlign::Start,
            ),
            (
                0,
                cx,
                M_T,
                M_L + pw - cx,
                cy - M_T,
                M_L + pw - 6.0,
                M_T + 14.0,
                TextAlign::Right,
            ),
            (
                2,
                M_L,
                cy,
                cx - M_L,
                M_T + ph - cy,
                M_L + 6.0,
                M_T + ph - 6.0,
                TextAlign::Start,
            ),
            (
                1,
                cx,
                cy,
                M_L + pw - cx,
                M_T + ph - cy,
                M_L + pw - 6.0,
                M_T + ph - 6.0,
                TextAlign::Right,
            ),
        ];
        const Q: [Quadrant; 4] = [
            Quadrant::Leading,
            Quadrant::Weakening,
            Quadrant::Lagging,
            Quadrant::Improving,
        ];
        let page = parse_color(&o.surface).map_or([0.0; 3], |c| [c[0], c[1], c[2]]);
        for (q, x, y, w, h, lx, ly, al) in quads {
            if w > 0.0 && h > 0.0 {
                out.push(Prim::Rect {
                    x,
                    y,
                    w,
                    h,
                    color: o.quad_fill[q].clone(),
                });
            }
            out.push(text(
                Q[q].label().into(),
                lx,
                ly,
                font(11.0, SANS, None),
                &readable(&o.muted, &o.quad_fill[q], page),
                al,
            ));
        }
        for (x0, y0, x1, y1) in [(cx, M_T, cx, M_T + ph), (M_L, cy, M_L + pw, cy)] {
            out.push(Prim::Stroke {
                path: vec![PathOp::MoveTo(x0, y0), PathOp::LineTo(x1, y1)],
                color: o.axis.clone(),
                width: 1.0,
                dash: vec![],
                cap: LineCap::Butt,
            });
        }
        // 刻度：兩端和中線 100
        let aligns = [TextAlign::Start, TextAlign::Center, TextAlign::Right];
        for (k, v) in [100.0 - xs, 100.0, 100.0 + xs].into_iter().enumerate() {
            out.push(text(
                to_fixed(v, 1),
                xy(v, 100.0).0,
                M_T + ph + 12.0,
                font(o.font_size, MONO, None),
                &o.muted,
                aligns[k],
            ));
        }
        for (k, v) in [100.0 - ys, 100.0, 100.0 + ys].into_iter().enumerate() {
            let dy = [0.0, 3.0, 8.0][k];
            out.push(text(
                to_fixed(v, 1),
                M_L - 4.0,
                xy(100.0, v).1 + dy,
                font(o.font_size, MONO, None),
                &o.muted,
                TextAlign::Right,
            ));
        }
        out.push(text(
            "RS-Ratio 相對強弱 →".into(),
            M_L + pw,
            o.height - 4.0,
            font(o.font_size, SANS, None),
            &o.muted,
            TextAlign::Right,
        ));
        // 縱軸標題：網站是轉 90 度的「RS-Momentum 相對動能 →」；Prim 沒有旋轉的字，改成貼左緣逐字直排
        // 「↑相對動能」（英文直排難讀，省掉），從最上面的刻度下一行起，不碰到中線 100 的刻度
        let lh = o.font_size + 2.0;
        let title: &[&str] = if o.vertical_title {
            &["↑", "相", "對", "動", "能"]
        } else {
            &[]
        };
        for (k, ch) in title.iter().enumerate() {
            out.push(text(
                ch.to_string(),
                o.font_size / 2.0 + 1.0,
                M_T + lh * (k as f64 + 2.0),
                font(o.font_size, SANS, None),
                &o.muted,
                TextAlign::Center,
            ));
        }

        let labels = self.label_places(hover);
        let mut names = vec![];
        let order = (0..self.series.len())
            .filter(|&i| Some(i) != hover)
            .chain(hover);
        for i in order {
            let s = &self.series[i];
            let on = hover == Some(i);
            let k = if hover.is_some() && !on && !o.focus {
                0.3
            } else {
                1.0
            };
            let mut pts: Vec<(f64, f64)> = s.tail.iter().map(|p| xy(p.ratio, p.momentum)).collect();
            if o.focus && !on {
                pts.drain(..pts.len() - 1);
            }
            if pts.len() > 1 {
                out.push(Prim::Stroke {
                    path: pts
                        .iter()
                        .enumerate()
                        .map(|(j, &(x, y))| {
                            if j == 0 {
                                PathOp::MoveTo(x, y)
                            } else {
                                PathOp::LineTo(x, y)
                            }
                        })
                        .collect(),
                    color: fade(if on { &o.foreground } else { &o.tail_line }, k),
                    width: if on { 2.0 } else { 1.0 },
                    dash: vec![],
                    cap: LineCap::Butt,
                });
            }
            for &(x, y) in &pts[..pts.len() - 1] {
                out.push(Prim::Fill {
                    path: circle(x, y, 1.5),
                    color: fade(&o.muted, k),
                });
            }
            let (x, y) = pts[pts.len() - 1];
            let r = if on { 5.0 } else { 4.0 };
            out.push(Prim::Fill {
                path: circle(x, y, r),
                color: fade(&o.foreground, k),
            });
            out.push(Prim::Stroke {
                path: circle(x, y, r),
                color: fade(&o.surface, k),
                width: 2.0,
                dash: vec![],
                cap: LineCap::Butt,
            });
            let (c, w) = if on {
                (&o.foreground, Some("600"))
            } else {
                (&o.muted, None)
            };
            let (lx, al) = match labels.get(i) {
                Some(None) => continue,
                Some(Some(true)) => (x - 7.0, TextAlign::Right),
                _ => (x + 7.0, TextAlign::Start),
            };
            // focus 時名字全部最後畫，不被後畫的點壓到
            (if o.focus { &mut names } else { &mut out }).push(text(
                short_name(&s.name),
                lx,
                y + 3.0,
                font(o.font_size, SANS, w),
                &fade(c, k),
                al,
            ));
        }
        out.extend(names);
        out
    }

    /// focus 時每類的名字放哪：None 不標、Some(false) 點的右邊、Some(true) 左邊；不是 focus 回空的（全標右邊）
    fn label_places(&self, hover: Option<usize>) -> Vec<Option<bool>> {
        let o = &self.options;
        if !o.focus {
            return vec![];
        }
        let prominence = |i: usize| {
            let p = self.series[i].tail.last().expect("尾巴不能是空的");
            (p.ratio - 100.0).hypot(p.momentum - 100.0)
        };
        let mut rank: Vec<usize> = (0..self.series.len()).collect();
        rank.sort_by(|&a, &b| prominence(b).total_cmp(&prominence(a)));
        let rank = hover
            .into_iter()
            .chain(rank.into_iter().filter(|&i| Some(i) != hover));
        let mut placed: Vec<[f64; 4]> = vec![];
        let dots: Vec<[f64; 4]> = (0..self.series.len())
            .map(|j| {
                let (x, y) = self.last_xy(j);
                [x - 5.0, y - 5.0, x + 5.0, y + 5.0]
            })
            .collect();
        let mut out = vec![None; self.series.len()];
        // 有上限時先每個象限標一類（點開就看得到「改善」有誰，不被離中心遠的象限佔滿），剩下的照突出度
        let rank: Vec<usize> = rank.collect();
        let first_round = o.label_limit.map(|_| (false, &rank));
        let mut named: Vec<Quadrant> = vec![];
        for (again, i) in first_round
            .into_iter()
            .chain([(true, &rank)])
            .flat_map(|(again, r)| r.iter().map(move |&i| (again, i)))
        {
            let quadrant = self.series[i].quadrant;
            if out[i].is_some() || (!again && named.contains(&quadrant)) {
                continue;
            }
            if o.label_limit
                .is_some_and(|n| placed.len() >= n + usize::from(hover.is_some()))
            {
                break;
            }
            let (x, y) = self.last_xy(i);
            // shortcut: 字寬用估的（中文 1 字＝字級、其他 0.6），沒拿 TextMeasurer；名字混很多英文才要改量真的
            let w: f64 = short_name(&self.series[i].name)
                .chars()
                .map(|c| if c.is_ascii() { 0.6 } else { 1.0 } * o.font_size)
                .sum();
            let rect = |left: bool| {
                let x0 = if left { x - 7.0 - w } else { x + 7.0 };
                [x0, y - 0.6 * o.font_size, x0 + w, y + 0.5 * o.font_size]
            };
            // 擋路的：已標的名字、別類的點（半徑 4＋外框 1）
            let free = |r: [f64; 4]| {
                let hit = |q: &[f64; 4]| r[0] < q[2] && q[0] < r[2] && r[1] < q[3] && q[1] < r[3];
                !placed.iter().any(hit) && !dots.iter().enumerate().any(|(j, q)| j != i && hit(q))
            };
            let fits_right = x + 7.0 + w <= o.width - M_R;
            let side = [!fits_right, fits_right]
                .into_iter()
                .find(|&left| free(rect(left)))
                .or((Some(i) == hover).then_some(!fits_right));
            if let Some(left) = side {
                placed.push(rect(left));
                out[i] = Some(left);
                named.push(quadrant);
            }
        }
        out
    }

    /// 游標下是哪一類：最新點周圍 12px 內，疊在上面的（後畫的）優先
    pub fn hit(&self, x: f64, y: f64) -> Option<usize> {
        (0..self.series.len()).rev().find(|&i| {
            let (px, py) = self.last_xy(i);
            (x - px).powi(2) + (y - py).powi(2) <= 144.0
        })
    }

    /// 停在第 i 類時的提示框（疊在 `render(Some(i))` 上面）：類股 · 象限、日期 · 強弱 · 動能、點一下看個別走勢。
    /// 放在最新點右上，右邊、上面超出就夾回圖內（網站 left = min(x+12, 寬−224)、top = y−64，都不小於 0）
    pub fn tooltip(&self, m: &dyn TextMeasurer, i: usize) -> Vec<Prim> {
        let o = &self.options;
        let s = &self.series[i];
        let p = s.tail.last().expect("尾巴不能是空的");
        let (px, py) = self.last_xy(i);
        let left = (px + 12.0).min(o.width - TIP_MAX_W).max(0.0);
        let top = (py - 64.0).max(0.0);
        let lines = [
            (
                format!("{} · {}", short_name(&s.name), s.quadrant.label()),
                SANS,
                o.foreground.clone(),
            ),
            (
                format!(
                    "{}/{} · 強弱 {} · 動能 {}",
                    &p.date[5..7],
                    &p.date[8..10],
                    to_fixed(p.ratio, 2),
                    to_fixed(p.momentum, 2)
                ),
                MONO,
                o.muted.clone(),
            ),
            ("點一下看個別走勢".into(), SANS, fade(&o.muted, 0.7)),
        ];
        let tw = lines
            .iter()
            .map(|(t, fam, _)| measure_text(m, t, &make_font(TIP_FONT, fam, None)))
            .fold(0.0, f64::max);
        let (w, h) = (tw + 2.0 * 8.0 + 2.0, 3.0 * TIP_LINE + 2.0 * 4.0 + 2.0);
        let mut out = vec![
            Prim::Fill {
                path: vec![PathOp::RoundRect(left, top, w, h, [4.0; 4])],
                color: fade(&o.surface, 0.95),
            },
            Prim::Stroke {
                path: vec![PathOp::RoundRect(
                    left + 0.5,
                    top + 0.5,
                    w - 1.0,
                    h - 1.0,
                    [3.5; 4],
                )],
                color: o.tip_border.clone(),
                width: 1.0,
                dash: vec![],
                cap: LineCap::Butt,
            },
        ];
        for (k, (t, fam, c)) in lines.into_iter().enumerate() {
            out.push(Prim::Text {
                text: t,
                x: left + 1.0 + 8.0,
                y: top + 1.0 + 4.0 + (k as f64 + 0.5) * TIP_LINE,
                font: make_font(TIP_FONT, fam, None),
                color: c,
                align: TextAlign::Start,
                baseline: TextBaseline::Middle,
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(name: &str, r: f64, m: f64) -> RrgSeries {
        RrgSeries {
            name: name.into(),
            tail: vec![RrgPoint {
                date: "2026-11-30".into(),
                ratio: r,
                momentum: m,
            }],
            quadrant: Quadrant::Leading,
        }
    }

    /// 縱軸標題逐字直排貼左緣：高 300、字 10，第一字基線 12 + 12×2 = 36，每字往下 12；
    /// 最上的刻度基線 12、中線 100 的刻度基線 12 + 128 + 3 = 143，都碰不到
    #[test]
    fn vertical_momentum_title_stacked_down_the_left_edge() {
        let mut rrg = Rrg {
            options: RrgOptions::quarktech(false, 452.0),
            series: vec![s("甲", 101.0, 101.0)],
        };
        let left = |rrg: &Rrg| {
            rrg.render(None)
                .into_iter()
                .filter(|p| matches!(p, Prim::Text { x, .. } if *x < 10.0))
                .count()
        };
        // 網站樣子（預設）沒有
        assert_eq!(left(&rrg), 0);
        rrg.options.vertical_title = true;
        let col: Vec<(String, f64, f64)> = rrg
            .render(None)
            .into_iter()
            .filter_map(|p| match p {
                Prim::Text { text, x, y, .. } if x < 10.0 => Some((text, x, y)),
                _ => None,
            })
            .collect();
        let want: Vec<(String, f64, f64)> = ["↑", "相", "對", "動", "能"]
            .iter()
            .enumerate()
            .map(|(k, c)| (c.to_string(), 6.0, 36.0 + 12.0 * k as f64))
            .collect();
        assert_eq!(col, want);
    }

    #[test]
    fn hit_picks_topmost_within_12px() {
        // 寬 452、高 300：圖區 400×256，軸 ±1.1（最遠 1 再留 10%）
        let rrg = Rrg {
            options: RrgOptions::quarktech(false, 452.0),
            series: vec![
                s("甲", 101.0, 101.0),
                s("乙", 101.0, 101.0),
                s("丙", 99.0, 99.0),
            ],
        };
        // 甲乙疊在一起：(40 + 2.1/2.2·400, 12 + 0.1/2.2·256) = (421.818…, 23.636…)，後畫的乙在上面
        assert_eq!(rrg.hit(421.8, 23.6), Some(1));
        assert_eq!(rrg.hit(421.8 + 11.9, 23.6), Some(1));
        assert_eq!(rrg.hit(421.8 + 12.1, 23.6), None);
        assert_eq!(rrg.hit(236.0, 140.0), None);
    }

    fn tail(name: &str, pts: &[(f64, f64)]) -> RrgSeries {
        RrgSeries {
            name: name.into(),
            tail: pts
                .iter()
                .map(|&(r, m)| RrgPoint {
                    date: "2026-11-30".into(),
                    ratio: r,
                    momentum: m,
                })
                .collect(),
            quadrant: Quadrant::Leading,
        }
    }

    fn focus(series: Vec<RrgSeries>, limit: Option<usize>) -> Rrg {
        let mut options = RrgOptions::quarktech(false, 452.0);
        options.focus = true;
        options.label_limit = limit;
        Rrg { options, series }
    }

    fn texts(p: &[Prim]) -> Vec<(String, f64, TextAlign)> {
        p.iter()
            .filter_map(|p| match p {
                Prim::Text { text, x, align, .. } => Some((text.clone(), *x, *align)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn focus_range_from_last_points_and_only_selected_tail() {
        // 最新點強弱最遠 2 → 尾巴的 110 只能撐到 3、再留 10%：±3.3；動能 ±1.1
        let rrg = focus(
            vec![
                tail("甲", &[(110.0, 100.0), (102.0, 101.0)]),
                tail("乙", &[(99.0, 99.0)]),
            ],
            None,
        );
        let t = texts(&rrg.render(None));
        assert!(t.iter().any(|(s, ..)| s == "103.3"));
        assert!(t.iter().any(|(s, ..)| s == "101.1"));
        let tails = |p: &[Prim]| -> Vec<Vec<PathOp>> {
            p.iter()
                .filter_map(|p| match p {
                    Prim::Stroke { path, .. }
                        if matches!(path.first(), Some(PathOp::MoveTo(..))) =>
                    {
                        Some(path.clone())
                    }
                    _ => None,
                })
                .skip(2) // 兩條中線
                .collect()
        };
        assert!(tails(&rrg.render(None)).is_empty());
        // 選甲：畫它的尾巴，110 貼右邊 40 + 400；動能 100 在正中 12 + 128
        let sel = tails(&rrg.render(Some(0)));
        assert_eq!(sel.len(), 1);
        let PathOp::MoveTo(x, y) = sel[0][0] else {
            panic!()
        };
        assert!(
            (x - 440.0).abs() < 1e-9 && (y - 140.0).abs() < 1e-9,
            "{x} {y}"
        );
    }

    #[test]
    fn focus_labels_skip_overlaps_flip_at_right_and_limit() {
        // 甲、乙幾乎同一點：較突出的甲標右邊、乙右邊被佔改標左邊；丙丁在右緣（421.8 + 7 + 20 > 440），名字改標左邊
        let rrg = focus(
            vec![
                tail("甲類指數", &[(99.0, 99.0)]),
                tail("乙類指數", &[(99.0, 99.05)]),
                tail("丙丁類指數", &[(101.0, 100.0)]),
            ],
            None,
        );
        let names = |p: &[Prim]| -> Vec<(String, TextAlign)> {
            texts(p)
                .into_iter()
                .skip(4) // 象限名
                // 左緣直排的縱軸標題不算
                .filter(|(s, x, _)| !s.is_ascii() && s.chars().count() <= 2 && *x > M_L)
                .map(|(s, _, a)| (s, a))
                .collect()
        };
        assert_eq!(
            names(&rrg.render(None)),
            vec![
                ("甲".into(), TextAlign::Start),
                ("乙".into(), TextAlign::Right),
                ("丙丁".into(), TextAlign::Right)
            ]
        );
        // 選中的乙先標右邊，甲換到左邊（乙最後畫）
        assert_eq!(
            names(&rrg.render(Some(1))),
            vec![
                ("甲".into(), TextAlign::Right),
                ("丙丁".into(), TextAlign::Right),
                ("乙".into(), TextAlign::Start)
            ]
        );
        // 名字全部最後畫（3 個名字在最上面）
        let all = rrg.render(None);
        assert!(all[all.len() - 3..]
            .iter()
            .all(|p| matches!(p, Prim::Text { .. })));
        // 名字不壓別類的點：甲右邊 12.7px 有乙的點 → 甲標左邊
        let rrg = focus(
            vec![
                tail("甲類指數", &[(99.0, 100.0)]),
                tail("乙類指數", &[(99.07, 100.0)]),
                tail("戊類指數", &[(101.0, 101.0)]),
            ],
            None,
        );
        assert_eq!(
            names(&rrg.render(None))[..2],
            [
                ("甲".into(), TextAlign::Right),
                ("乙".into(), TextAlign::Start)
            ]
        );
        // 10 類散開、只標 8 個
        let many = (0..10)
            .map(|i| {
                let a = i as f64 * 0.6;
                tail(
                    &format!("{}類指數", char::from_u32(0x4e00 + i).unwrap()),
                    &[(100.0 + a.cos(), 100.0 + a.sin())],
                )
            })
            .collect();
        assert_eq!(names(&focus(many, Some(8)).render(None)).len(), 8);
        // 有上限時每個有點的象限先各標一類：改善那類離中心最近，也要標到
        let mut near = tail("改類指數", &[(99.5, 100.5)]);
        near.quadrant = Quadrant::Improving;
        let rrg = focus(
            vec![
                tail("甲類指數", &[(102.0, 102.0)]),
                tail("乙類指數", &[(102.0, 101.0)]),
                near,
            ],
            Some(2),
        );
        assert_eq!(
            names(&rrg.render(None)),
            vec![
                ("甲".into(), TextAlign::Start),
                ("改".into(), TextAlign::Start)
            ]
        );
    }

    /// 象限名字在自己那塊底色上分得開（對比 4.5 以上），深淺兩套
    #[test]
    fn quadrant_labels_are_legible() {
        for dark in [true, false] {
            let o = RrgOptions::quarktech(dark, 600.0);
            let page = parse_color(&o.surface).unwrap();
            let prims = Rrg {
                options: o.clone(),
                series: Vec::new(),
            }
            .render(None);
            for (q, fill) in [
                Quadrant::Leading,
                Quadrant::Weakening,
                Quadrant::Lagging,
                Quadrant::Improving,
            ]
            .iter()
            .zip(&o.quad_fill)
            {
                let color = prims
                    .iter()
                    .find_map(|p| match p {
                        Prim::Text { text, color, .. } if text == q.label() => Some(color),
                        _ => None,
                    })
                    .unwrap();
                let page = [page[0], page[1], page[2]];
                assert_eq!(&readable(color, fill, page), color, "{dark} {fill}");
            }
        }
    }
}
