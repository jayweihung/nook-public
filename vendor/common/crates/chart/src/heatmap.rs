//! 熱力圖：照 plotly.js 3.3.0 的 heatmap trace（`traces/heatmap/plot.js` 的 default 畫法＝有 xgap/ygap 時一格一個 fillRect）
//! 和類別軸（`plots/cartesian/axes.js` 的 prepTicks／autoTicks／makeLabelFns）。設定照網站指數貢獻
//! `ContributionHeatmap.tsx`：固定邊界（不 automargin）、x、y 都是類別軸、格線和刻度用 plotly 預設色。
//!
//! 座標都是 CSS 像素，原點在整張圖左上角。資料 `z[j][i]` 是 `y[j]` 那列、`x[i]` 那欄；plotly 的 y 軸由下往上，
//! `y[0]` 在最下面。
use crate::helpers::color::parse_color;
use crate::helpers::js::{number_to_string, to_fixed};
use crate::render::text::{make_font, measure_text, TextMeasurer};
use crate::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};
use crate::rrg::RrgSeries;

/// plotly 預設字型（網站 baseLayout 沒改 family）
const FONT_FAMILY: &str = "\"Open Sans\", verdana, arial, sans-serif";
/// Drawing 的 MID_SHIFT：文字垂直置中的位移（字級的倍數）
const MID_SHIFT: f64 = 0.35;

#[derive(Clone, Debug)]
pub struct HeatmapOptions {
    pub width: f64,
    pub height: f64,
    /// margin l r t b
    pub margin: [f64; 4],
    pub zmin: f64,
    pub zmax: f64,
    /// (0～1 的位置, 顏色)，照位置排好
    pub colorscale: Vec<(f64, String)>,
    pub xgap: f64,
    pub ygap: f64,
    /// x 軸 nticks（0＝plotly 預設：軸長 / round(1.2 × 字級)）
    pub x_nticks: f64,
    pub x_font_size: f64,
    pub y_font_size: f64,
    pub font_color: String,
    pub tick_color: String,
    pub tick_len: f64,
    /// 提示框的值：None＝「類股 ±1.23 點」（指數貢獻）；Some("動能")＝「類股 動能 101.23」
    pub hover_label: Option<String>,
    /// App 用（網站沒有，預設 false）：右邊畫直的色階圖例（最上 zmax、最下 zmin，標 5 個值），圖區往左讓出 LEGEND_W
    pub show_legend: bool,
    /// 色階的 z 換回要印的值（指數貢獻的 z 是壓縮過的點數、輪動是動能 − 100）
    pub legend_value: fn(f64) -> f64,
    /// 圖例數字的小數位
    pub legend_decimals: usize,
    /// 分級上色（網站類股輪動 SectorRotationHeatmap）：有的話不用 colorscale 內插，照 |漲跌%| 分 5 級（見 `TIERS`），
    /// 圖例改成每一級一格、標上範圍
    pub tiers: Option<Tiers>,
    /// x 軸只在這幾欄標字（例如每月第一個交易日）；None＝plotly 自動挑
    pub x_label_at: Option<Vec<usize>>,
}

/// 分級上色用的顏色（網站 token：bg-up、bg-down、bg-surface-2）
#[derive(Clone, Debug)]
pub struct Tiers {
    pub up: String,
    pub down: String,
    pub flat: String,
}

/// 網站 cellClass 的級距：|漲跌%| 小於第一個數是平盤灰（surface-2 的 60%）；再來 <1、<2、<4、≥4 漲跌色各 25%、45%、70%、100%。
/// 沒資料是 surface-2 的 30%。網站和 App 同一組（S1 類股輪動熱力圖）
const TIERS: [(f64, f64); 4] = [(1.0, 0.25), (2.0, 0.45), (4.0, 0.70), (f64::INFINITY, 1.0)];
const FLAT_BELOW: f64 = 0.25;
/// 分級圖例佔的寬：左空 8、色塊 10、字前空 4、字（11px「−0.25~1%」約 53）
const TIER_LEGEND_W: f64 = 84.0;

/// 色階圖例佔的寬：左空 8、色條 10、字前空 4、字（11px「+12.3」約 33）
const LEGEND_W: f64 = 60.0;
const LEGEND_BAR: f64 = 10.0;
const LEGEND_FONT: f64 = 11.0;

impl HeatmapOptions {
    /// 網站指數貢獻熱力圖（ContributionHeatmap）：下跌綠、0 是 usePlotlyTheme 的 heatmapCenter（貼近背景的灰，跟沒資料的透明格
    /// 分得開）、上漲紅；不畫格線（格子之間本來就有間隔）；
    /// margin 96/8/4/28、間隔 1px、x 軸 nticks 12、y 軸字 10px；字色照 usePlotlyTheme。大小和 zmin/zmax 要另外給。
    pub fn quarktech(dark: bool) -> Self {
        Self {
            width: 0.0,
            height: 0.0,
            margin: [96.0, 8.0, 4.0, 28.0],
            zmin: -1.0,
            zmax: 1.0,
            colorscale: vec![
                (0.0, "#26a69a".into()),
                (0.5, if dark { "#141416" } else { "#f7f7f8" }.into()),
                (1.0, "#ef5350".into()),
            ],
            xgap: 1.0,
            ygap: 1.0,
            x_nticks: 12.0,
            x_font_size: 12.0,
            y_font_size: 10.0,
            font_color: if dark { "#a1a1aa" } else { "#71717a" }.into(),
            tick_color: "#444".into(),
            tick_len: 5.0,
            hover_label: None,
            show_legend: false,
            legend_value: |z| z,
            legend_decimals: 1,
            tiers: None,
            x_label_at: None,
        }
    }
}

pub struct Heatmap {
    pub options: HeatmapOptions,
    pub x: Vec<String>,
    pub y: Vec<String>,
    pub z: Vec<Vec<Option<f64>>>,
    /// 提示框印的值（plotly 的 customdata，同 z 的形狀）；空的就印 z
    pub hover_values: Vec<Vec<Option<f64>>>,
}

/// plotly 提示框（components/fx：hoverlabel 預設、HOVERARROWSIZE 6、HOVERTEXTPAD 3、Arial 13px）
pub(crate) const HOVER_FONT: &str = "Arial, sans-serif";
pub(crate) const HOVER_FONT_SIZE: f64 = 13.0;
pub(crate) const HOVER_ARROW: f64 = 6.0;
pub(crate) const HOVER_PAD: f64 = 3.0;
/// Arial 的字型行高（hhea ascender 1854、descender 434，unitsPerEm 2048）：瀏覽器 getBBox 量 SVG 文字是整個行高，
/// 不是 TextMetrics（textBaseline middle 的字框），所以上下用字級算、只有寬度跟量字器拿
pub(crate) const ARIAL_ASCENT: f64 = 1854.0 / 2048.0;
pub(crate) const ARIAL_DESCENT: f64 = 434.0 / 2048.0;
/// svg_text_utils 的 LINE_SPACING
pub(crate) const LINE_SPACING: f64 = 1.3;

/// 類別軸：範圍 [-0.5, n-0.5] 對到 `len` 像素；`rev`（y 軸）是由下往上
struct CatAxis {
    n: usize,
    len: f64,
    rev: bool,
}

impl CatAxis {
    fn l2p(&self, v: f64) -> f64 {
        let p = (v + 0.5) * self.len / self.n as f64;
        if self.rev {
            self.len - p
        } else {
            p
        }
    }

    /// prepTicks＋autoTicks（category）：dtick = ceil(max(範圍 / nt, 1))，從 0 開始
    fn ticks(&self, nt: f64) -> Vec<usize> {
        let dtick = (self.n as f64 / nt).max(1.0).ceil() as usize;
        (0..self.n).step_by(dtick.max(1)).collect()
    }
}

impl Heatmap {
    fn axes(&self) -> (CatAxis, CatAxis) {
        let o = &self.options;
        let [l, r, t, b] = o.margin;
        (
            CatAxis {
                n: self.x.len(),
                len: o.width - l - r - self.legend_width(),
                rev: false,
            },
            CatAxis {
                n: self.y.len(),
                len: o.height - t - b,
                rev: true,
            },
        )
    }

    fn legend_width(&self) -> f64 {
        match (self.options.show_legend, &self.options.tiers) {
            (false, _) => 0.0,
            (true, None) => LEGEND_W,
            (true, Some(_)) => TIER_LEGEND_W,
        }
    }

    /// 分級上色：v 是漲跌%（None＝沒資料）
    fn tier_color(t: &Tiers, v: Option<f64>) -> String {
        let with_alpha = |c: &str, k: f64| {
            let [r, g, b, a] = parse_color(c).unwrap_or([0.0, 0.0, 0.0, 1.0]);
            format!("rgba({r},{g},{b},{})", number_to_string(a * k))
        };
        let Some(v) = v.filter(|v| v.is_finite()) else {
            return "rgba(0,0,0,0)".into();
        };
        if v.abs() < FLAT_BELOW {
            return with_alpha(&t.flat, 0.6);
        }
        let k = TIERS
            .iter()
            .find(|(below, _)| v.abs() < *below)
            .map_or(1.0, |x| x.1);
        // 到這裡 |v| ≥ 0.25，不會是 0
        with_alpha(if v.is_sign_negative() { &t.down } else { &t.up }, k)
    }

    /// 格子的顏色（makeColorScaleFunc：RGBA 四個值各自線性內插、超出範圍夾住；setColor 再把 RGB 四捨五入）
    fn color(&self, v: Option<f64>) -> String {
        let o = &self.options;
        if let Some(t) = &o.tiers {
            return Self::tier_color(t, v);
        }
        let Some(v) = v.filter(|v| v.is_finite()) else {
            return "rgba(0,0,0,0)".into();
        };
        let stops: Vec<(f64, [f64; 4])> = o
            .colorscale
            .iter()
            .map(|(p, c)| {
                let [r, g, b, a] = parse_color(c).unwrap_or([0.0; 4]);
                (o.zmin + p * (o.zmax - o.zmin), [r, g, b, a])
            })
            .collect();
        let c = match stops.iter().position(|s| v < s.0) {
            Some(0) => stops[0].1,
            None => stops[stops.len() - 1].1,
            Some(i) => {
                let ((d0, c0), (d1, c1)) = (stops[i - 1], stops[i]);
                let t = (v - d0) / (d1 - d0);
                std::array::from_fn(|k| c0[k] + (c1[k] - c0[k]) * t)
            }
        };
        format!(
            "rgba({},{},{},{})",
            c[0].round(),
            c[1].round(),
            c[2].round(),
            number_to_string(c[3])
        )
    }

    pub fn render(&self) -> Vec<Prim> {
        let o = &self.options;
        let [l, _, t, _] = o.margin;
        let (xa, ya) = self.axes();
        let (w, h) = (xa.len, ya.len);
        // 版面還沒排好、視窗比邊界還小：沒有畫圖區
        if w <= 0.0 || h <= 0.0 {
            return Vec::new();
        }
        let x_nt = if o.x_nticks > 0.0 {
            o.x_nticks
        } else {
            w / (1.2 * o.x_font_size).round()
        };
        let y_nt = h / (1.2 * o.y_font_size).round();
        let xt = (o.x_label_at.clone())
            .map(|v| v.into_iter().filter(|&i| i < xa.n).collect())
            .unwrap_or_else(|| xa.ticks(x_nt));
        let yt = ya.ticks(y_nt);
        let line = |x0: f64, y0: f64, x1: f64, y1: f64, color: &str| Prim::Stroke {
            path: vec![PathOp::MoveTo(x0, y0), PathOp::LineTo(x1, y1)],
            color: color.into(),
            width: 1.0,
            dash: Vec::new(),
            cap: LineCap::Butt,
        };
        let text = |s: &str, x: f64, y: f64, size: f64, align: TextAlign| Prim::Text {
            text: s.into(),
            x,
            y,
            font: make_font(size, FONT_FAMILY, None),
            color: o.font_color.clone(),
            align,
            baseline: TextBaseline::Alphabetic,
        };
        let mut out = Vec::new();
        // 格子：邊界取整數像素，間隔從右、下扣掉（左、上只扣 floor(gap/2)）
        let xpx = |i: usize| (xa.l2p(i as f64 - 0.5)).round().clamp(0.0, w.round());
        let ypx = |j: usize| (ya.l2p(j as f64 - 0.5)).round().clamp(0.0, h.round());
        let (gl, gt) = ((o.xgap / 2.0).floor(), (o.ygap / 2.0).floor());
        for (j, row) in self.z.iter().enumerate() {
            let (y0, y1) = (ypx(j + 1), ypx(j));
            if y0 == y1 {
                continue;
            }
            for i in 0..xa.n {
                let (x0, x1) = (xpx(i), xpx(i + 1));
                if x0 == x1 {
                    continue;
                }
                let (v, cx, cy) = (row.get(i).copied().flatten(), l + x0 + gl, t + y0 + gt);
                let (cw, ch) = (x1 - x0 - o.xgap, y1 - y0 - o.ygap);
                out.push(Prim::Rect {
                    x: cx,
                    y: cy,
                    w: cw,
                    h: ch,
                    color: self.color(v),
                });
                if let (Some(t), None) = (&o.tiers, v) {
                    out.push(missing_outline(t, cx, cy, cw, ch));
                }
            }
        }
        // x 軸（下）：刻度往下 tick_len，文字基線在 刻度＋0.2×字級＋字級 下面（makeLabelFns）
        let xb = t + h + 1.0;
        for &i in &xt {
            let x = l + xa.l2p(i as f64);
            out.push(line(x, xb, x, xb + o.tick_len, &o.tick_color));
        }
        for &i in &xt {
            let x = l + xa.l2p(i as f64);
            let y = xb + o.tick_len + 0.2 * o.x_font_size + o.x_font_size;
            out.push(text(&self.x[i], x, y, o.x_font_size, TextAlign::Center));
        }
        // y 軸（左）：刻度往左，文字靠右對齊、垂直置中
        let yl = l - 1.0;
        for &j in &yt {
            let y = t + ya.l2p(j as f64);
            out.push(line(yl, y, yl - o.tick_len, y, &o.tick_color));
        }
        for &j in &yt {
            let y = t + ya.l2p(j as f64) + MID_SHIFT * o.y_font_size;
            let x = yl - o.tick_len - 0.2 * o.y_font_size;
            out.push(text(&self.y[j], x, y, o.y_font_size, TextAlign::Right));
        }
        if o.show_legend && h > 0.0 {
            match &o.tiers {
                Some(tiers) => {
                    Self::render_tier_legend(tiers, &mut out, l + w + 8.0, t, h, &o.font_color)
                }
                None => self.render_legend(&mut out, l + w + 8.0, t, h),
            }
        }
        out
    }

    /// 分級圖例：由上到下 ≥+4% … ±0.25% … ≤−4%、無資料，一級一格（每個顏色都標得出代表多少）；格高最多 14
    fn render_tier_legend(
        t: &Tiers,
        out: &mut Vec<Prim>,
        x: f64,
        top: f64,
        h: f64,
        font_color: &str,
    ) {
        let items: [(Option<f64>, &str); 10] = [
            (Some(4.0), "≥ +4%"),
            (Some(2.0), "+2~4%"),
            (Some(1.0), "+1~2%"),
            (Some(0.25), "+0.25~1%"),
            (Some(0.0), "±0.25%"),
            (Some(-0.25), "−0.25~1%"),
            (Some(-1.0), "−1~2%"),
            (Some(-2.0), "−2~4%"),
            (Some(-4.0), "≤ −4%"),
            (None, "無資料"),
        ];
        let step = (h / items.len() as f64).min(14.0);
        for (k, (v, label)) in items.iter().enumerate() {
            let y = top + k as f64 * step;
            out.push(Prim::Rect {
                x,
                y: y + 1.0,
                w: LEGEND_BAR,
                h: step - 2.0,
                color: Self::tier_color(t, *v),
            });
            out.push(Prim::Text {
                text: (*label).into(),
                x: x + LEGEND_BAR + 4.0,
                y: y + step / 2.0,
                font: make_font(LEGEND_FONT.min(step), FONT_FAMILY, None),
                color: font_color.into(),
                align: TextAlign::Left,
                baseline: TextBaseline::Middle,
            });
            // 圖例要先「色塊、字」成對，框放最後
            if v.is_none() {
                out.push(missing_outline(t, x, y + 1.0, LEGEND_BAR, step - 2.0));
            }
        }
    }

    /// 直的色階：上 zmax、下 zmin，每 2px 一段；旁邊標 zmax、一半、0（中間）、一半、zmin 換回的值，正的加「+」
    fn render_legend(&self, out: &mut Vec<Prim>, x: f64, t: f64, h: f64) {
        let o = &self.options;
        let z_at = |q: f64| o.zmax - q * (o.zmax - o.zmin);
        let mut y = 0.0;
        while y < h {
            let step = (h - y).min(2.0);
            out.push(Prim::Rect {
                x,
                y: t + y,
                w: LEGEND_BAR,
                h: step,
                color: self.color(Some(z_at((y + step / 2.0) / h))),
            });
            y += step;
        }
        for k in 0..5 {
            let q = k as f64 / 4.0;
            let v = (o.legend_value)(z_at(q));
            let s = to_fixed(v, o.legend_decimals);
            let s = if v > 0.0 && (o.legend_value)(0.0) == 0.0 {
                format!("+{s}")
            } else {
                s
            };
            out.push(Prim::Text {
                text: s,
                x: x + LEGEND_BAR + 4.0,
                // 圖例比一行字還矮時 clamp 的上下界會顛倒，用 min／max
                y: (t + q * h)
                    .min(t + h - LEGEND_FONT / 2.0)
                    .max(t + LEGEND_FONT / 2.0),
                font: make_font(LEGEND_FONT, FONT_FAMILY, None),
                color: o.font_color.clone(),
                align: TextAlign::Left,
                baseline: TextBaseline::Middle,
            });
        }
    }
}

impl Heatmap {
    /// 網站指數貢獻熱力圖：`sectors` 是 (類股, 每天點數)，照整段 |點數| 總和由大到小排好（後端給的順序），貢獻最大的畫最上面。
    /// 上色用 `sign(v)·ln(1+|v|)` 壓縮，色階上下限是壓縮後 |值| 的 95 百分位（ContributionHeatmap 的 toColorScale、colorCap）。
    pub fn contribution(
        dark: bool,
        width: f64,
        height: f64,
        dates: Vec<String>,
        sectors: &[(String, Vec<Option<f64>>)],
    ) -> Self {
        let rows: Vec<&(String, Vec<Option<f64>>)> = sectors.iter().rev().collect();
        let z: Vec<Vec<Option<f64>>> = rows
            .iter()
            .map(|(_, pts)| {
                pts.iter()
                    .map(|v| v.map(|v| v.signum() * v.abs().ln_1p()))
                    .collect()
            })
            .collect();
        let cap = color_cap(z.iter().flatten().flatten().copied());
        let mut options = HeatmapOptions::quarktech(dark);
        (options.width, options.height, options.zmin, options.zmax) = (width, height, -cap, cap);
        options.legend_value = |z| z.signum() * z.abs().exp_m1();
        Self {
            options,
            x: dates,
            y: rows.iter().map(|(s, _)| s.clone()).collect(),
            z,
            hover_values: rows.iter().map(|(_, pts)| pts.clone()).collect(),
        }
    }

    /// 網站類股輪動熱力圖（/market/sector-ranking 預設分頁，SectorRotationHeatmap）：`dates` 是交易日（YYYY-MM-DD，舊到新），
    /// `sectors` 是 (類股, 每天漲跌%)，呼叫端照最新一天漲跌% 大到小排好，第一個畫最上面。分級上色（見 `TIERS`），
    /// 每月第一個交易日那欄標 MM/DD，提示框「類股  MM/DD  +x.xx%」；類股名去掉「類指數」。圖例要畫另開 `options.show_legend`
    pub fn sector_daily(
        dark: bool,
        width: f64,
        height: f64,
        dates: &[String],
        sectors: &[(String, Vec<Option<f64>>)],
    ) -> Self {
        let rows: Vec<&(String, Vec<Option<f64>>)> = sectors.iter().rev().collect();
        let mut options = HeatmapOptions::quarktech(dark);
        (options.width, options.height) = (width, height);
        options.x_font_size = 10.0;
        options.tiers = Some(Tiers {
            up: if dark { "#ef5350" } else { "#dc2626" }.into(),
            down: if dark { "#26a69a" } else { "#16a34a" }.into(),
            // 網站是 surface-2（深 #141416／淺 #f7f7f8），貼著底色幾乎看不見，平盤和沒資料分不出來；App 改用看得到的灰
            // （zinc-600／zinc-300），平盤 60% 填色、沒資料只描框
            flat: if dark { "#52525b" } else { "#d4d4d8" }.into(),
        });
        options.x_label_at = Some(
            (0..dates.len())
                .filter(|&i| i == 0 || dates[i].get(..7) != dates[i - 1].get(..7))
                .collect(),
        );
        Self {
            options,
            x: dates
                .iter()
                .map(|d| d.get(5..).unwrap_or(d).replace('-', "/"))
                .collect(),
            y: rows.iter().map(|(s, _)| s.replace("類指數", "")).collect(),
            z: rows.iter().map(|(_, v)| v.clone()).collect(),
            hover_values: Vec::new(),
        }
    }

    /// 類股輪動熱力格（App 類股頁，網站沒有這張；資料是 RRG 那支 API 的 tail）：列是類股、欄是 tail 的日期（MM/DD），
    /// 最新一天動能最強的在最上面；顏色是「動能 − 100」（100 持平），色階上下限同指數貢獻取 95 百分位；提示框印動能。
    /// 日期照第一類的 tail，別類缺那天就空格。
    pub fn rotation(dark: bool, width: f64, height: f64, series: &[RrgSeries]) -> Self {
        let dates: Vec<String> = series
            .first()
            .map(|s| s.tail.iter().map(|p| p.date.clone()).collect())
            .unwrap_or_default();
        let latest = |s: &RrgSeries| s.tail.last().map_or(f64::NEG_INFINITY, |p| p.momentum);
        let mut rows: Vec<&RrgSeries> = series.iter().collect();
        rows.sort_by(|a, b| latest(a).total_cmp(&latest(b)));
        let momentum: Vec<Vec<Option<f64>>> = rows
            .iter()
            .map(|s| {
                dates
                    .iter()
                    .map(|d| s.tail.iter().find(|p| &p.date == d).map(|p| p.momentum))
                    .collect()
            })
            .collect();
        let z: Vec<Vec<Option<f64>>> = momentum
            .iter()
            .map(|r| r.iter().map(|v| v.map(|v| v - 100.0)).collect())
            .collect();
        let cap = color_cap(z.iter().flatten().flatten().copied());
        let mut options = HeatmapOptions::quarktech(dark);
        (options.width, options.height, options.zmin, options.zmax) = (width, height, -cap, cap);
        options.hover_label = Some("動能".into());
        options.legend_value = |z| z + 100.0;
        Self {
            options,
            x: dates
                .iter()
                .map(|d| d.get(5..).unwrap_or(d).replace('-', "/"))
                .collect(),
            y: rows.iter().map(|s| s.name.replace("類指數", "")).collect(),
            z,
            hover_values: momentum,
        }
    }

    /// 游標下的格子 (欄 i, 列 j)（`x[i]`、`y[j]`）；不在圖區回 None。網站點格子（plotly_click）拿到的就是這格的日期和類股
    pub fn cell_at(&self, x: f64, y: f64) -> Option<(usize, usize)> {
        let [l, _, t, _] = self.options.margin;
        let (xa, ya) = self.axes();
        let (px, py) = (x - l, y - t);
        if xa.n == 0 || ya.n == 0 || !(0.0..xa.len).contains(&px) || !(0.0..ya.len).contains(&py) {
            return None;
        }
        let i = (px / xa.len * xa.n as f64) as usize;
        let j = ya.n - 1 - (py / ya.len * ya.n as f64) as usize;
        Some((i, j))
    }
}

impl Heatmap {
    /// 游標停在 (欄 i, 列 j) 時的提示框：日期／類股 ±點數（兩位小數），沒資料印「無資料」（網站 customdata 先格式化好的
    /// 字串；plotly 3.3.0 的 `+.2f` 會被 adjustFormat 改壞、退回原值，所以不靠它）。照 plotly fx/hover.js：放格子右邊，放不下改左邊，都不行置中夾在圖內；
    /// 上下夾在整張圖內。座標同 render()。
    pub fn hover(&self, m: &dyn TextMeasurer, i: usize, j: usize) -> Vec<Prim> {
        let o = &self.options;
        let (Some(xs), Some(ys)) = (self.x.get(i), self.y.get(j)) else {
            return Vec::new();
        };
        let [l, _, t, _] = o.margin;
        let (xa, ya) = self.axes();
        let vals = if self.hover_values.is_empty() {
            &self.z
        } else {
            &self.hover_values
        };
        let v = vals.get(j).and_then(|r| r.get(i).copied().flatten());
        let lines: Vec<String> = if o.tiers.is_some() {
            // 網站類股輪動：「類股  MM/DD  +x.xx%」一行
            vec![match v {
                Some(v) => format!(
                    "{ys}  {xs}  {}{}%",
                    if v >= 0.0 { "+" } else { "" },
                    to_fixed(v, 2)
                ),
                None => format!("{ys}  {xs}  無資料"),
            }]
        } else {
            vec![
                xs.clone(),
                match (v, &o.hover_label) {
                    (Some(v), Some(label)) => format!("{ys} {label} {}", to_fixed(v, 2)),
                    (Some(v), None) => format!(
                        "{ys} {}{} 點",
                        if v >= 0.0 { "+" } else { "" },
                        to_fixed(v, 2)
                    ),
                    (None, _) => format!("{ys} 無資料"),
                },
            ]
        };
        // 格子中心、寬（heatmap hoverPoints 的 x0/x1 是格子邊界，沒扣間隔）
        let (x0, x1) = (xa.l2p(i as f64 - 0.5), xa.l2p(i as f64 + 0.5));
        hover_box(
            m,
            &lines,
            l + x0,
            l + x1,
            t + ya.l2p(j as f64),
            o.width,
            o.height,
        )
    }
}

/// 分級熱力圖沒資料的格子：不填色、只描一圈 1px 的灰框（深色底上淡灰填色看不出來，跟平盤分不開）
fn missing_outline(t: &Tiers, x: f64, y: f64, w: f64, h: f64) -> Prim {
    let (x0, y0, x1, y1) = (x + 0.5, y + 0.5, x + w - 0.5, y + h - 0.5);
    Prim::Stroke {
        path: vec![
            PathOp::MoveTo(x0, y0),
            PathOp::LineTo(x1, y0),
            PathOp::LineTo(x1, y1),
            PathOp::LineTo(x0, y1),
            PathOp::LineTo(x0, y0),
        ],
        color: t.flat.clone(),
        width: 1.0,
        dash: Vec::new(),
        cap: LineCap::Butt,
    }
}

/// colorCap：|值|（不含 0）排序後第 floor(n×0.95) 個，最小 0.01；全是 0 回 1
fn color_cap(values: impl Iterator<Item = f64>) -> f64 {
    let mut abs: Vec<f64> = values.map(f64::abs).filter(|v| *v > 0.0).collect();
    if abs.is_empty() {
        return 1.0;
    }
    abs.sort_by(f64::total_cmp);
    abs[(abs.len() as f64 * 0.95) as usize].max(0.01)
}

/// plotly 的單一提示框（fx/hover.js createHoverText＋hoverAvoidOverlaps＋alignHoverText，沒有數值塊）：#444 底白框白字
/// Arial 13px，指著 x0..x1 那段的中間高度 y；放右邊，放不下改左邊，都不行置中夾在圖內；上下夾在 width×height 的圖內。
/// 熱力圖、瀑布圖共用。
pub(crate) fn hover_box(
    m: &dyn TextMeasurer,
    lines: &[String],
    x0: f64,
    x1: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Vec<Prim> {
    let font = make_font(HOVER_FONT_SIZE, HOVER_FONT, None);
    let tw = lines
        .iter()
        .map(|s| measure_text(m, s, &font))
        .fold(0.0, f64::max);
    let th = (ARIAL_ASCENT + ARIAL_DESCENT) * HOVER_FONT_SIZE
        + (lines.len() - 1) as f64 * LINE_SPACING * HOVER_FONT_SIZE;
    let (bx, by) = (tw + 2.0 * HOVER_PAD, th + 2.0 * HOVER_PAD);
    let mut htx = (x0 + x1) / 2.0;
    let hty = y;
    let dx = (x1 - x0).abs();
    let total = tw + HOVER_ARROW + HOVER_PAD;
    let sign = if htx + dx / 2.0 + total <= width {
        htx += dx / 2.0;
        1.0
    } else if htx - dx / 2.0 - total >= 0.0 {
        htx -= dx / 2.0;
        -1.0
    } else {
        htx -= (htx + total / 2.0 - width).max(0.0);
        htx += (total / 2.0 - htx).max(0.0);
        0.0
    };
    // hoverAvoidOverlaps：框夾在整張圖的上下緣之間
    let off = hty.clamp(by / 2.0, (height - by / 2.0).max(by / 2.0)) - hty;
    let p = |x: f64, y: f64| (htx + x, hty + y);
    let pts: Vec<(f64, f64)> = if sign == 0.0 {
        let (x0, y0) = (-bx / 2.0, off - by / 2.0);
        vec![
            p(x0, y0),
            p(x0 + bx, y0),
            p(x0 + bx, y0 + by),
            p(x0, y0 + by),
        ]
    } else {
        let a = sign * HOVER_ARROW;
        vec![
            p(0.0, 0.0),
            p(a, HOVER_ARROW + off),
            p(a, off + by / 2.0),
            p(a + sign * bx, off + by / 2.0),
            p(a + sign * bx, off - by / 2.0),
            p(a, off - by / 2.0),
            p(a, off - HOVER_ARROW),
        ]
    };
    let mut path: Vec<PathOp> = pts
        .iter()
        .enumerate()
        .map(|(k, &(x, y))| {
            if k == 0 {
                PathOp::MoveTo(x, y)
            } else {
                PathOp::LineTo(x, y)
            }
        })
        .collect();
    path.push(PathOp::Close);
    let mut out = vec![
        Prim::Fill {
            path: path.clone(),
            color: "#444".into(),
        },
        Prim::Stroke {
            path,
            color: "#fff".into(),
            width: 1.0,
            dash: Vec::new(),
            cap: LineCap::Butt,
        },
    ];
    let tx = htx + sign * (HOVER_ARROW + HOVER_PAD);
    let ty = hty + off + ARIAL_ASCENT * HOVER_FONT_SIZE - by / 2.0 + HOVER_PAD;
    let align = match sign as i8 {
        1 => TextAlign::Start,
        -1 => TextAlign::Right,
        _ => TextAlign::Center,
    };
    for (k, s) in lines.iter().enumerate() {
        out.push(Prim::Text {
            text: s.clone(),
            x: tx,
            y: ty + k as f64 * LINE_SPACING * HOVER_FONT_SIZE,
            font: font.clone(),
            color: "#fff".into(),
            align,
            baseline: TextBaseline::Alphabetic,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sector_daily_tiers_labels_and_hover() {
        let dates: Vec<String> = ["2026-10-30", "2026-11-02", "2026-11-03", "2026-12-01"]
            .map(String::from)
            .into();
        let sectors = [
            (
                "半導體類指數".to_string(),
                vec![Some(4.0), Some(3.99), Some(1.0), Some(0.99)],
            ),
            (
                "航運類指數".to_string(),
                vec![Some(0.25), Some(0.2499), Some(-0.2499), None],
            ),
            (
                "金融保險類指數".to_string(),
                vec![Some(-0.25), Some(-1.0), Some(-2.0), Some(-4.5)],
            ),
        ];
        let mut h = Heatmap::sector_daily(true, 400.0, 200.0, &dates, &sectors);
        // 第一個（最新漲最多）畫最上面＝y 的最後一個
        assert_eq!(h.y, ["金融保險", "航運", "半導體"]);
        assert_eq!(h.x, ["10/30", "11/02", "11/03", "12/01"]);
        // 每月第一個交易日標字
        assert_eq!(h.options.x_label_at, Some(vec![0, 1, 3]));
        let c = |j: usize, i: usize| h.color(h.z[j][i]);
        assert_eq!(c(2, 0), "rgba(239,83,80,1)");
        assert_eq!(c(2, 1), "rgba(239,83,80,0.7)");
        assert_eq!(c(2, 2), "rgba(239,83,80,0.45)");
        assert_eq!(c(2, 3), "rgba(239,83,80,0.25)");
        assert_eq!(c(1, 0), "rgba(239,83,80,0.25)");
        assert_eq!(c(1, 1), "rgba(82,82,91,0.6)");
        assert_eq!(c(1, 2), "rgba(82,82,91,0.6)");
        assert_eq!(c(1, 3), "rgba(0,0,0,0)");
        assert_eq!(c(0, 0), "rgba(38,166,154,0.25)");
        assert_eq!(c(0, 1), "rgba(38,166,154,0.45)");
        assert_eq!(c(0, 2), "rgba(38,166,154,0.7)");
        assert_eq!(c(0, 3), "rgba(38,166,154,1)");
        let m = crate::render::text::FixedWidthMeasurer;
        let texts = |p: Vec<Prim>| -> Vec<String> {
            p.into_iter()
                .filter_map(|p| match p {
                    Prim::Text { text, .. } => Some(text),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(texts(h.hover(&m, 3, 2)), ["半導體  12/01  +0.99%"]);
        assert_eq!(texts(h.hover(&m, 3, 0)), ["金融保險  12/01  -4.50%"]);
        assert_eq!(texts(h.hover(&m, 3, 1)), ["航運  12/01  無資料"]);
        // x 軸只標那三欄；圖例：沒開不畫，開了 10 格、每格的色跟格子同一套
        let x_labels = |h: &Heatmap| -> Vec<String> {
            texts(h.render())
                .into_iter()
                .filter(|s| s.contains('/'))
                .collect()
        };
        assert_eq!(x_labels(&h), ["10/30", "11/02", "12/01"]);
        assert!(!texts(h.render()).contains(&"±0.25%".to_string()));
        // 呼叫端給的欄位超出範圍：略過，不會出錯
        h.options.x_label_at = Some(vec![0, 4, 9]);
        assert_eq!(x_labels(&h), ["10/30"]);
        h.options.x_label_at = Some(vec![0, 1, 3]);
        h.options.show_legend = true;
        let p = h.render();
        let legend: Vec<(String, String)> = p
            .windows(2)
            .filter_map(|w| match (&w[0], &w[1]) {
                (Prim::Rect { color, x, .. }, Prim::Text { text, .. }) if *x > 300.0 => {
                    Some((text.clone(), color.clone()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(legend.len(), 10);
        let colors: Vec<&str> = legend.iter().map(|l| l.1.as_str()).collect();
        assert_eq!(
            colors,
            [
                "rgba(239,83,80,1)",
                "rgba(239,83,80,0.7)",
                "rgba(239,83,80,0.45)",
                "rgba(239,83,80,0.25)",
                "rgba(82,82,91,0.6)",
                "rgba(38,166,154,0.25)",
                "rgba(38,166,154,0.45)",
                "rgba(38,166,154,0.7)",
                "rgba(38,166,154,1)",
                "rgba(0,0,0,0)",
            ]
        );
        assert_eq!(legend[0], ("≥ +4%".into(), "rgba(239,83,80,1)".into()));
        assert_eq!(legend[4], ("±0.25%".into(), "rgba(82,82,91,0.6)".into()));
        assert_eq!(legend[8], ("≤ −4%".into(), "rgba(38,166,154,1)".into()));
        assert_eq!(legend[9], ("無資料".into(), "rgba(0,0,0,0)".into()));
        // 沒資料：格子和圖例那格各描一圈灰框（航運 12/01 一格＋圖例一格）
        let outlines = p
            .iter()
            .filter(|p| matches!(p, Prim::Stroke { color, path, .. } if color == "#52525b" && path.len() == 5))
            .count();
        assert_eq!(outlines, 2);
        // 框貼著格子內縮 0.5（1px 線剛好落在格子邊上）：航運 12/01 那格在 x 96+159、y 4+56，寬 53−1、高 56−1
        let ring = |x: f64, y: f64, w: f64, h: f64| {
            let (x0, y0, x1, y1) = (x + 0.5, y + 0.5, x + w - 0.5, y + h - 0.5);
            vec![
                PathOp::MoveTo(x0, y0),
                PathOp::LineTo(x1, y0),
                PathOp::LineTo(x1, y1),
                PathOp::LineTo(x0, y1),
                PathOp::LineTo(x0, y0),
            ]
        };
        let pos = p
            .iter()
            .position(|q| matches!(q, Prim::Stroke { color, .. } if color == "#52525b"))
            .unwrap();
        assert!(
            matches!(&p[pos - 1], Prim::Rect { x, y, w, h, .. } if (*x, *y, *w, *h) == (255.0, 60.0, 52.0, 55.0))
        );
        assert!(
            matches!(&p[pos], Prim::Stroke { path, .. } if *path == ring(255.0, 60.0, 52.0, 55.0)),
            "{:?} {:?}",
            p[pos - 1],
            p[pos]
        );
        // 間隔 3：左、上扣 floor(3/2)=1，寬高扣 3
        let mut g = Heatmap::sector_daily(true, 400.0, 200.0, &dates, &sectors);
        (g.options.xgap, g.options.ygap, g.options.show_legend) = (3.0, 3.0, true);
        let gp = g.render();
        let gpos = gp
            .iter()
            .position(|q| matches!(q, Prim::Stroke { color, .. } if color == "#52525b"))
            .unwrap();
        assert!(
            matches!(&gp[gpos - 1], Prim::Rect { x, y, w, h, .. } if (*x, *y, *w, *h) == (256.0, 61.0, 50.0, 53.0))
        );
        // 圖例那格（第 10 格：y = 4 + 9×14 + 1、高 12）
        let last = p
            .iter()
            .rposition(|q| matches!(q, Prim::Stroke { .. }))
            .unwrap();
        assert!(
            matches!(&p[last], Prim::Stroke { path, .. } if *path == ring(316.0, 131.0, 10.0, 12.0))
        );
        // 圖區讓出 84：最右一格的右緣在 400 − 8 − 84
        let right = p
            .iter()
            .filter_map(|p| match p {
                Prim::Rect { x, w, .. } if *x < 300.0 => Some(x + w),
                _ => None,
            })
            .fold(0.0, f64::max);
        assert_eq!(right, 400.0 - 8.0 - 84.0 - 1.0);
        // 淺色
        let l = Heatmap::sector_daily(false, 400.0, 200.0, &dates, &sectors);
        assert_eq!(l.color(Some(5.0)), "rgba(220,38,38,1)");
        assert_eq!(l.color(Some(-5.0)), "rgba(22,163,74,1)");
        assert_eq!(l.color(None), "rgba(0,0,0,0)");
        assert_eq!(l.color(Some(0.1)), "rgba(212,212,216,0.6)");
    }

    /// 分級圖例的位置：圖區右邊 8px 起；一格最高 14（圖區矮就平分），色塊上下各留 1、字在格子正中、字級不超過格高
    #[test]
    fn tier_legend_geometry() {
        let dates: Vec<String> = ["2026-11-02", "2026-11-03"].map(String::from).into();
        let rows: Vec<(String, Vec<Option<f64>>)> = (0..21)
            .map(|k| (format!("S{k:02}"), vec![Some(1.0), None]))
            .collect();
        let legend = |height: f64| -> Vec<Prim> {
            let mut h = Heatmap::sector_daily(true, 400.0, height, &dates, &rows);
            h.options.show_legend = true;
            h.render()
                .into_iter()
                .filter(|p| match p {
                    Prim::Rect { x, .. } | Prim::Text { x, .. } => *x > 310.0,
                    _ => false,
                })
                .collect()
        };
        // 圖區 l 96、寬 400 − 96 − 8 − 84 = 212 → 圖例 x = 96 + 212 + 8 = 316，字在 316 + 10 + 4
        let tall = legend(200.0); // 圖區高 168 → 一格 14
        assert_eq!(tall.len(), 20);
        let rect = |p: &Prim| match p {
            Prim::Rect { x, y, w, h, .. } => (*x, *y, *w, *h),
            _ => panic!("{p:?}"),
        };
        let text = |p: &Prim| match p {
            Prim::Text { x, y, font, .. } => (*x, *y, font.clone()),
            _ => panic!("{p:?}"),
        };
        assert_eq!(rect(&tall[0]), (316.0, 5.0, 10.0, 12.0));
        assert_eq!(rect(&tall[18]), (316.0, 4.0 + 9.0 * 14.0 + 1.0, 10.0, 12.0));
        let (tx, ty, f) = text(&tall[1]);
        assert_eq!((tx, ty), (330.0, 11.0));
        assert!(f.contains("11px"), "{f}");
        assert_eq!(text(&tall[19]).1, 4.0 + 9.0 * 14.0 + 7.0);
        let short = legend(82.0); // 圖區高 50 → 一格 5、字 5px
        assert_eq!(rect(&short[2]), (316.0, 4.0 + 5.0 + 1.0, 10.0, 3.0));
        let (_, ty, f) = text(&short[3]);
        assert_eq!(ty, 4.0 + 5.0 + 2.5);
        assert!(f.contains("5px"), "{f}");
        // 沒分級的連續色階圖例也在圖區右邊 8px：寬 400 − 96 − 8 − 60 = 236 → x = 340
        let mut c = Heatmap::sector_daily(true, 400.0, 200.0, &dates, &rows);
        (c.options.tiers, c.options.show_legend) = (None, true);
        let lx = c
            .render()
            .into_iter()
            .filter_map(|p| match p {
                Prim::Rect { x, w, .. } if w == LEGEND_BAR => Some(x),
                _ => None,
            })
            .fold(f64::NAN, f64::min);
        assert_eq!(lx, 340.0);
        // 圖區高 0：不畫圖例
        assert!(legend(32.0).is_empty());
        // y 軸字：21 列、圖區高 120 → 每列 12 字級 10 → 一個字 round(12) 高，可放 10 個 → 每 3 列標一個
        let mut h = Heatmap::sector_daily(true, 400.0, 152.0, &dates, &rows);
        h.options.show_legend = true;
        let ys: Vec<String> = h
            .render()
            .into_iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } if text.starts_with('S') => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(ys.len(), 7, "{ys:?}");
    }

    #[test]
    fn cap_is_95th_percentile_of_nonzero() {
        // 20 個非 0：floor(20×0.95)=19 → 最大那個；0 不算
        let v: Vec<f64> = (1..=20).map(f64::from).chain([0.0, 0.0]).collect();
        assert_eq!(color_cap(v.into_iter()), 20.0);
        // 100 個：第 95 個（0 起算）＝96
        assert_eq!(color_cap((1..=100).map(f64::from)), 96.0);
        assert_eq!(color_cap([0.0, -0.001].into_iter()), 0.01);
        assert_eq!(color_cap([0.0].into_iter()), 1.0);
    }

    #[test]
    fn rotation_rows_by_latest_momentum() {
        use crate::rrg::{Quadrant, RrgPoint};
        let s = |name: &str, m: &[f64]| RrgSeries {
            name: name.into(),
            tail: m
                .iter()
                .enumerate()
                .map(|(k, &momentum)| RrgPoint {
                    date: format!("2026-11-{:02}", 24 + k),
                    ratio: 100.0,
                    momentum,
                })
                .collect(),
            quadrant: Quadrant::Leading,
        };
        let mut short = s("航運類指數", &[99.0, 98.5]);
        short.tail.remove(0); // 缺 11/24
        let h = Heatmap::rotation(
            true,
            400.0,
            200.0,
            &[
                s("半導體類指數", &[101.0, 102.5]),
                s("金融保險類指數", &[100.2, 99.0]),
                short,
            ],
        );
        assert_eq!(h.x, ["11/24", "11/25"]);
        // y[0] 在最下面：最新動能 98.5、99、102.5 → 半導體在最上面
        assert_eq!(h.y, ["航運", "金融保險", "半導體"]);
        assert_eq!(h.z[0], [None, Some(-1.5)]);
        assert_eq!(h.hover_values[2], [Some(101.0), Some(102.5)]);
        // 非 0 的 |動能−100|：1.5、0.2、1.0、1.0、2.5 → 95 百分位是最大的 2.5
        assert_eq!((h.options.zmin, h.options.zmax), (-2.5, 2.5));
        let texts: Vec<String> = h
            .hover(&crate::render::text::FixedWidthMeasurer, 1, 2)
            .into_iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["11/25", "半導體 動能 102.50"]);
    }

    #[test]
    fn contribution_rows_and_compression() {
        let s = |n: &str, v: &[f64]| (n.to_string(), v.iter().map(|&x| Some(x)).collect());
        let h = Heatmap::contribution(
            true,
            200.0,
            100.0,
            vec!["d1".into(), "d2".into()],
            &[s("半導體", &[10.0, -3.0]), s("航運", &[0.5, 0.0])],
        );
        // 第一個（貢獻最大）在最上面＝y 的最後一個
        assert_eq!(h.y, ["航運", "半導體"]);
        assert_eq!(h.z[1][1], Some(-(4.0f64).ln()));
        assert_eq!(h.options.zmax, (11.0f64).ln());
        // 圖區 l96 t4、寬 96 高 68：左上角那格是 (欄 0, 列 1＝半導體)，右下是 (1, 0)
        assert_eq!(h.cell_at(97.0, 5.0), Some((0, 1)));
        assert_eq!(h.cell_at(191.0, 71.0), Some((1, 0)));
        assert_eq!(h.cell_at(95.0, 5.0), None);
        assert_eq!(h.cell_at(97.0, 72.0), None);
        // 提示框印原始點數（不是壓縮後的）
        let m = crate::render::text::FixedWidthMeasurer;
        let txt: Vec<String> = h
            .hover(&m, 1, 1)
            .into_iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(txt, ["d2", "半導體 -3.00 點"]);
    }
}
