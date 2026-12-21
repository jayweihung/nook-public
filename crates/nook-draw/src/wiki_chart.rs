//! Wiki 頁裡的圖（網頁 `<div class="wiki-chart">`，lightweight-charts 畫）：K 線、籌碼、產業集中度。
//! 跟網頁 quarktech-wiki 的 wiki-chart.inline.js 同一套：payload 由後端 wiki_trading_charts.py、wiki_case_charts.py 算好，
//! 這裡只照它畫；用 qt-chart（lightweight-charts 的 Rust 移植）的 ChartStack，桌面畫 Prim、Android 寫成 SVG 放進頁面。
//! 網頁預設鎖定（不吃頁面捲動），App 一樣整段塞滿（fitContent）、不能拖；滑鼠滑過有十字線（hover）。

use qt_chart::chart::{
    Bar, Chart, ChartOptions, Histogram, HistogramOptions, Line, LineOptions, MarkerPosition,
    MarkerShape, PriceLine, SeriesMarker,
};
use qt_chart::formatters::Formatter;
use qt_chart::model::horz_scale_time::{HorzTime, Locale};
use qt_chart::render::svg::Layer;
pub use qt_chart::render::text::TextMeasurer;
use qt_chart::render::text::{FixedWidthMeasurer, TextMetrics};
use qt_chart::render::LineStyle;
use qt_chart::stack::{ChartStack, StackFrame};
use serde_json::Value;

/// 網頁寫死的紅漲綠跌
const UP: &str = "#d62728";
const DOWN: &str = "#2ca02c";
/// 網頁的高：K 線 320（有量時價 260＋量 90）、籌碼每格 110、產業集中度 260
const KLINE_H: f64 = 320.0;
const PRICE_PANE: f64 = 260.0;
const VOLUME_PANE: f64 = 90.0;
const CHIPS_PANE: f64 = 110.0;
const SECTOR_H: f64 = 260.0;

/// 網頁從 Quartz 的 CSS 變數讀的那幾個色
#[derive(Clone, Debug)]
pub struct Palette {
    /// --darkgray：軸上的字、停損線
    pub text: String,
    /// --gray：淡的（回檔窗、平盤量、沒警示的產業）
    pub faint: String,
    /// --lightgray：格線、軸線、分隔線
    pub grid: String,
    /// --secondary：第一條均線、事件圓點、籌碼長條
    pub ma20: String,
    /// --tertiary：第二條均線、出場線、籌碼的線
    pub ma60: String,
}

impl Palette {
    /// 深淺底都看得清楚的一組（Android 的 Wiki 頁是 WebView，Rust 不知道現在是深色還淺色）
    pub fn neutral() -> Self {
        Self {
            text: "#8a8a8a".into(),
            faint: "#9a9a9a".into(),
            grid: "rgba(138, 138, 138, 0.25)".into(),
            ma20: "#4f86b0".into(),
            ma60: "#84a59d".into(),
        }
    }
}

pub struct WikiChart {
    /// payload 的 title（網頁畫在圖上方的標題列）；沒有是空字串
    pub title: String,
    /// 圖的高（CSS 像素），照網頁
    pub height: f64,
    width: f64,
    stack: ChartStack,
}

impl WikiChart {
    /// `kind` 是 data-chart（kline、chips、sector），`payload` 是 data-payload 的 JSON；
    /// 看不懂、沒有資料回 None（網頁同樣不畫）。`measurer` 每個 pane 叫一次
    pub fn new(
        kind: &str,
        payload: &str,
        p: &Palette,
        width: f64,
        measurer: &dyn Fn() -> Box<dyn TextMeasurer>,
    ) -> Option<Self> {
        let d: Value = serde_json::from_str(payload).ok()?;
        let new_chart = |h: f64| Chart::new(options(p), measurer(), width, h);
        let (stack, height) = match kind {
            "kline" => kline(&d, p, width, &new_chart)?,
            "chips" => chips(&d, p, width, &new_chart)?,
            "sector" => sector(&d, p, width, &new_chart)?,
            _ => return None,
        };
        let mut c = Self {
            title: d["title"].as_str().unwrap_or_default().to_string(),
            height,
            width,
            stack,
        };
        c.stack.separator_color = p.grid.clone();
        c.stack.fit_content();
        Some(c)
    }

    /// 寬度變了：重排、再塞滿（App 不能拖，塞滿才看得到整段）；沒變不做事
    pub fn resize(&mut self, width: f64) {
        if (width - self.width).abs() < 0.5 {
            return;
        }
        self.width = width;
        self.stack.resize(width, self.height);
        self.stack.fit_content();
    }

    /// 滑鼠在圖上的位置（CSS 像素，從左上角）；None 或滑到軸上是離開。要重畫時回 true
    pub fn hover(&mut self, at: Option<(f64, f64)>) -> bool {
        let w = self.stack.pane(0).layout().pane_width;
        match at.filter(|&(x, y)| (0.0..w).contains(&x) && (0.0..self.height).contains(&y)) {
            Some((x, y)) => {
                self.stack.set_crosshair_position(x, y);
                true
            }
            None => {
                let was = self.stack.crosshair_pane().is_some();
                self.stack.clear_crosshair();
                was
            }
        }
    }

    pub fn render(&mut self) -> StackFrame {
        self.stack.render()
    }

    /// 整張圖寫成 SVG（Android 放進 Wiki 頁）。`id` 要每張不同：SVG 的裁切框 id 在同一頁裡會撞
    pub fn svg(&mut self, id: usize) -> String {
        self.render()
            .svg(1.0, "transparent", &self.stack.separator_color, &[])
            .replace("id=\"c", &format!("id=\"w{id}c"))
            .replace("url(#c", &format!("url(#w{id}c"))
            .replace("id=\"g", &format!("id=\"w{id}g"))
            .replace("url(#g", &format!("url(#w{id}g"))
    }
}

/// 一個 frame 照畫的順序分層（同 StackFrame::svg、qt-desktop 的 paint）：原點、裁切框（CSS 像素）、圖形
pub fn layers(f: &StackFrame) -> Vec<Layer<'_>> {
    let mut out = Vec::new();
    for pf in &f.panes {
        let (fr, t) = (&pf.frame, pf.top);
        let l = &fr.layout;
        let (pw, ph, aw, ah, lw) = (
            l.pane_width,
            l.pane_height,
            l.price_axis_width,
            l.time_axis_height,
            l.left_axis_width,
        );
        let list = [
            (lw, lw, t, pw, ph, &fr.pane),
            (lw, lw, t, pw, ph, &fr.pane_top),
            (lw + pw, lw + pw, t, aw, ph, &fr.price_axis),
            (lw + pw, lw + pw, t, aw, ph, &fr.price_axis_top),
            (0.0, 0.0, t, lw, ph, &fr.left_axis),
            (0.0, 0.0, t, lw, ph, &fr.left_axis_top),
            (lw, lw, t + ph, pw, ah, &fr.time_axis),
            (lw, lw, t + ph, pw, ah, &fr.time_axis_top),
            (lw, 0.0, t, lw + pw + aw, ph, &fr.overlay),
        ];
        out.extend(list.into_iter().map(|(x, mx, y, w, h, prims)| Layer {
            origin: (x, y),
            clip: (mx, y, w, h),
            prims,
        }));
    }
    out
}

/// 量中文字比 FixedWidthMeasurer（每字 0.6 字級）準一點：非 ASCII 算一個字級寬。Android 寫 SVG 時用（沒有真的字型可量）
pub struct EstMeasurer;

impl TextMeasurer for EstMeasurer {
    fn measure(&self, text: &str, font: &str) -> TextMetrics {
        let m = FixedWidthMeasurer.measure(text, font);
        let ascii = text.chars().filter(char::is_ascii).count();
        let wide = text.chars().count() - ascii;
        let em = if ascii > 0 {
            m.width / text.chars().count() as f64 / 0.6
        } else {
            FixedWidthMeasurer.measure("0", font).width / 0.6
        };
        TextMetrics {
            width: em * (ascii as f64 * 0.6 + wide as f64),
            ..m
        }
    }
}

/// 網頁 baseOptions：透明底、格線和軸線用 --lightgray、價格軸上 15% 下 8% 留白、兩頭固定
fn options(p: &Palette) -> ChartOptions {
    let mut o = ChartOptions {
        locale: Locale::ZhTw,
        text_color: p.text.clone(),
        background: "transparent".into(),
        date_format: "yyyy-MM-dd".into(),
        // 網頁沒有：最左、最右那根的標記字會被切掉一半（產業集中度第一根的產業名），往內推
        marker_text_spread: true,
        ..ChartOptions::default()
    };
    o.grid_vert.color = p.grid.clone();
    o.grid_horz.color = p.grid.clone();
    // 軸上那塊數字的底：預設的近黑在深色主題看不見
    o.crosshair.vert_line.label_background_color = p.text.clone();
    o.crosshair.horz_line.label_background_color = p.text.clone();
    let ps = &mut o.right_price_scale;
    ps.border_color = p.grid.clone();
    (ps.scale_margins_top, ps.scale_margins_bottom) = (0.15, 0.08);
    let ts = &mut o.time_scale;
    ts.border_color = p.grid.clone();
    (ts.fix_left_edge, ts.fix_right_edge) = (true, true);
    let c = &mut o.candlestick;
    (c.up_color, c.border_up_color, c.wick_up_color) = (UP.into(), UP.into(), UP.into());
    (c.down_color, c.border_down_color, c.wick_down_color) =
        (DOWN.into(), DOWN.into(), DOWN.into());
    (c.last_value_visible, c.price_line_visible) = (false, false);
    o
}

fn times(d: &Value) -> Option<Vec<HorzTime>> {
    let t = d["t"].as_array()?;
    let t: Option<Vec<_>> = t
        .iter()
        .map(|v| v.as_str().and_then(HorzTime::parse_business_day))
        .collect();
    t.filter(|t| !t.is_empty())
}

fn nums(v: &Value) -> Vec<Option<f64>> {
    v.as_array()
        .map(|a| a.iter().map(Value::as_f64).collect())
        .unwrap_or_default()
}

fn at(v: &[Option<f64>], i: usize) -> Option<f64> {
    v.get(i).copied().flatten()
}

fn line(values: Vec<Option<f64>>, color: &str, title: &str) -> Line {
    Line {
        values,
        options: LineOptions {
            title: title.into(),
            ..LineOptions::moving_average(color)
        },
    }
}

/// 量的刻度：1.2億、35萬（同網頁）。看絕對值、小的取整數：軸量寬度時會格式化範圍外的負值，
/// 網頁的 String(x) 在那裡印出一長串小數、把價格軸撐到 150px
fn volume_label(x: f64) -> String {
    let a = x.abs();
    if a >= 1e8 {
        format!("{:.1}億", x / 1e8)
    } else if a >= 1e4 {
        format!("{}萬", (x / 1e4).round())
    } else {
        format!("{}", x.round() + 0.0)
    }
}

type NewChart<'a> = dyn Fn(f64) -> Chart + 'a;

/// 網頁 drawKline：K 棒、均線（自訂 lines 或 ma20／ma60）、價位線（撐開縮放）、標記；有量時下面多一格量
fn kline(d: &Value, p: &Palette, width: f64, new_chart: &NewChart) -> Option<(ChartStack, f64)> {
    let t = times(d)?;
    let [o, h, l, c] = ["o", "h", "l", "c"].map(|k| nums(&d[k]));
    // shortcut: 沒收盤的那根（網頁畫成空白點、留一格）直接跳過，均線、量跟著跳；要留空格再改 set_data_with_whitespace
    let keep: Vec<usize> = (0..t.len())
        .filter(|&i| [&o, &h, &l, &c].iter().all(|s| at(s, i).is_some()))
        .collect();
    if keep.is_empty() {
        return None;
    }
    let pick = |s: &[Option<f64>]| keep.iter().map(|&i| at(s, i)).collect::<Vec<_>>();
    let kt: Vec<HorzTime> = keep.iter().map(|&i| t[i]).collect();
    let bars: Vec<Bar> = keep
        .iter()
        .map(|&i| Bar {
            time: t[i],
            open: at(&o, i).unwrap_or_default(),
            high: at(&h, i).unwrap_or_default(),
            low: at(&l, i).unwrap_or_default(),
            close: at(&c, i).unwrap_or_default(),
            volume: 0.0,
        })
        .collect();
    let v = nums(&d["v"]);
    let has_vol = v.iter().any(Option::is_some);
    let height = if has_vol {
        PRICE_PANE + VOLUME_PANE
    } else {
        KLINE_H
    };
    let mut main = new_chart(height);
    main.set_data(bars.clone());

    let custom: Vec<(Vec<Option<f64>>, &str, String)> = d["lines"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, ln)| {
            let color = [&p.ma20, &p.ma60, &p.faint][i % 3].as_str();
            let label = ln["label"].as_str().unwrap_or_default().to_string();
            (nums(&ln["v"]), color, label)
        })
        .collect();
    let series = if custom.is_empty() {
        vec![
            (nums(&d["ma20"]), p.ma20.as_str(), "MA20".to_string()),
            (nums(&d["ma60"]), p.ma60.as_str(), "MA60".to_string()),
        ]
    } else {
        custom
    };
    main.set_lines(
        series
            .into_iter()
            .filter(|(v, _, _)| v.iter().any(Option::is_some))
            .map(|(v, color, title)| line(pick(&v), color, &title))
            .collect(),
    );

    main.set_price_lines(
        d["levels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| {
                let color = match x["tone"].as_str() {
                    Some("stop") => &p.text,
                    Some("exit") => &p.ma60,
                    _ => &p.faint,
                };
                Some(PriceLine {
                    price: x["px"].as_f64()?,
                    color: color.clone(),
                    line_style: LineStyle::Dashed,
                    title: x["label"].as_str().unwrap_or_default().into(),
                    // 價位常在 K 棒範圍外（回檔窗下緣 −25%），撐開縮放才看得到（網頁 autoscaleInfoProvider）
                    autoscale: true,
                    ..PriceLine::default()
                })
            })
            .collect(),
    );

    main.set_markers(
        d["marks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| {
                let time = HorzTime::parse_business_day(m["t"].as_str()?)?;
                let note = m["kind"].as_str() == Some("note");
                let buy = m["buy"].as_bool().unwrap_or(false);
                let (position, shape, color) = if note {
                    (
                        MarkerPosition::AboveBar,
                        MarkerShape::Circle,
                        p.ma20.as_str(),
                    )
                } else if buy {
                    (MarkerPosition::BelowBar, MarkerShape::ArrowUp, UP)
                } else {
                    (MarkerPosition::AboveBar, MarkerShape::ArrowDown, DOWN)
                };
                Some(SeriesMarker {
                    time,
                    position,
                    shape,
                    color: color.into(),
                    text: m["short"].as_str().unwrap_or_default().into(),
                    size: 1.0,
                })
            })
            .collect(),
    );

    let mut stack = ChartStack::new(main, width, height);
    if has_vol {
        stack.set_stretch(0, PRICE_PANE);
        let mut vol = new_chart(height);
        vol.set_times(kt);
        // 漲跌照收盤比前一根收盤（第一根比開盤），平盤灰
        let colors = bars
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let prev = if i > 0 { bars[i - 1].close } else { b.open };
                let c = if b.close > prev {
                    UP
                } else if b.close < prev {
                    DOWN
                } else {
                    &p.faint
                };
                Some(c.to_string())
            })
            .collect();
        vol.set_histograms(vec![Histogram {
            values: pick(&v),
            colors,
            options: HistogramOptions {
                color: p.faint.clone(),
                title: d["vlabel"].as_str().unwrap_or("量").into(),
                price_format: Formatter::custom(1.0, volume_label),
                ..HistogramOptions::default()
            },
        }]);
        stack.add_pane(vol, VOLUME_PANE);
    }
    Some((stack, height))
}

/// 網頁 drawChips：一格一個 pane、各自 Y 軸；bar 依正負紅綠，線用 --tertiary
fn chips(d: &Value, p: &Palette, width: f64, new_chart: &NewChart) -> Option<(ChartStack, f64)> {
    let t = times(d)?;
    let panels = d["panels"].as_array().filter(|a| !a.is_empty())?;
    let height = CHIPS_PANE * panels.len() as f64;
    let mut stack: Option<ChartStack> = None;
    for panel in panels {
        let mut c = new_chart(height);
        c.set_times(t.clone());
        let v = nums(&panel["v"]);
        let title = panel["title"].as_str().unwrap_or_default();
        if panel["style"].as_str() == Some("bar") {
            let colors = v
                .iter()
                .map(|x| x.map(|x| if x >= 0.0 { UP } else { DOWN }.to_string()))
                .collect();
            c.set_histograms(vec![Histogram {
                values: v,
                colors,
                options: HistogramOptions {
                    color: p.ma20.clone(),
                    title: title.into(),
                    ..HistogramOptions::default()
                },
            }]);
        } else {
            c.set_lines(vec![line(v, &p.ma60, title)]);
        }
        match &mut stack {
            None => {
                let mut s = ChartStack::new(c, width, height);
                s.set_stretch(0, CHIPS_PANE);
                stack = Some(s);
            }
            Some(s) => {
                s.add_pane(c, CHIPS_PANE);
            }
        }
    }
    Some((stack?, height))
}

/// 網頁 drawSector：產業集中度直條（警示的紅、其他淡），只在換產業那根標名字
fn sector(d: &Value, p: &Palette, width: f64, new_chart: &NewChart) -> Option<(ChartStack, f64)> {
    let t = times(d)?;
    let pct = nums(&d["pct"]);
    let warn: Vec<bool> = d["warn"]
        .as_array()
        .map(|a| a.iter().map(|w| w.as_bool().unwrap_or(false)).collect())
        .unwrap_or_default();
    let color = |i: usize| {
        if warn.get(i).copied().unwrap_or(false) {
            UP.to_string()
        } else {
            p.faint.clone()
        }
    };
    let mut c = new_chart(SECTOR_H);
    c.set_times(t.clone());
    c.set_histograms(vec![Histogram {
        values: pct.clone(),
        colors: (0..t.len()).map(|i| Some(color(i))).collect(),
        options: HistogramOptions {
            color: p.faint.clone(),
            price_format: Formatter::custom(0.01, |v| format!("{v:.1}%")),
            ..HistogramOptions::default()
        },
    }]);
    let labels = d["labels"].as_array().cloned().unwrap_or_default();
    c.set_markers(
        labels
            .iter()
            .enumerate()
            .filter_map(|(i, name)| {
                Some(SeriesMarker {
                    time: *t.get(i)?,
                    // 沒有 K 棒，標在直條頂上（網頁 aboveBar 對直方圖就是值的位置）
                    position: MarkerPosition::AtPriceTop(at(&pct, i)?),
                    shape: MarkerShape::Circle,
                    color: color(i),
                    text: name.as_str()?.into(),
                    size: 1.0,
                })
            })
            .collect(),
    );
    Some((ChartStack::new(c, width, SECTOR_H), SECTOR_H))
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::Prim;

    fn m() -> Box<dyn TextMeasurer> {
        Box::new(EstMeasurer)
    }

    fn build(kind: &str, payload: &str) -> Option<WikiChart> {
        WikiChart::new(kind, payload, &Palette::neutral(), 600.0, &m)
    }

    fn rects(f: &StackFrame, color: &str) -> usize {
        layers(f)
            .iter()
            .flat_map(|l| l.prims.iter())
            .filter(|p| matches!(p, Prim::Rect { color: c, .. } | Prim::Fill { color: c, .. } if c == color))
            .count()
    }

    fn texts(f: &StackFrame) -> Vec<String> {
        layers(f)
            .iter()
            .flat_map(|l| l.prims.iter())
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    const KLINE: &str = r#"{"title":"2330 突破","t":["2024-01-02","2024-01-03","2024-01-04","2024-01-05"],
        "o":[10,11,12,11],"h":[12,13,13,12],"l":[9,10,11,10],"c":[11,12,null,10],
        "v":[200000,300000000,5000,100],"lines":[{"label":"MA50","v":[null,11,11.5,11]}],
        "levels":[{"px":5,"tone":"stop","label":"停損"}],
        "marks":[{"t":"2024-01-03","kind":"note","short":"①"},{"t":"2024-01-05","buy":true,"short":"買"}]}"#;

    #[test]
    fn k線_有量多一格_價位線撐開() {
        let mut c = build("kline", KLINE).unwrap();
        assert_eq!(c.title, "2330 突破");
        assert_eq!(c.height, PRICE_PANE + VOLUME_PANE);
        let f = c.render();
        assert_eq!(f.panes.len(), 2);
        // 3 根有收盤（null 那根跳過）：漲、漲、跌
        assert!(rects(&f, UP) >= 2 && rects(&f, DOWN) >= 1);
        let tx = texts(&f);
        for want in ["MA50", "停損", "①", "買", "量"] {
            assert!(tx.iter().any(|t| t == want), "少了 {want}：{tx:?}");
        }
        // 價格軸不被量的刻度撐寬（之前 158px）
        assert!(
            f.panes[0].frame.layout.price_axis_width < 80.0,
            "{:?}",
            f.panes[0].frame.layout
        );
        // 停損 5 在 K 棒範圍（9–13）外，撐開後價格軸刻度要低到 5 附近
        assert!(
            tx.iter().any(|t| t.parse::<f64>().is_ok_and(|v| v <= 6.0)),
            "{tx:?}"
        );
    }

    #[test]
    fn 滑過有十字線_離開就收掉() {
        let mut c = build("kline", KLINE).unwrap();
        c.stack.render();
        let day = |c: &mut WikiChart| texts(&c.render()).iter().any(|t| t == "2024-01-03");
        assert!(!day(&mut c));
        // 三根塞滿，中間那根是 1/3；滑在量那一格，價格那格也有直線
        let x = c.stack.pane(0).layout().pane_width / 2.0;
        assert!(c.hover(Some((x, 300.0))));
        assert!(day(&mut c));
        assert!(!c.render().panes[0].frame.pane_top.is_empty());
        // 滑到價格軸上、滑出去：收掉，第二次不用再重畫
        assert!(c.hover(Some((599.0, 100.0))));
        assert!(!day(&mut c));
        assert!(!c.hover(None));
    }

    #[test]
    fn k線_沒量一格_舊的均線欄位() {
        let p = r#"{"t":["2024-01-02","2024-01-03"],"o":[1,2],"h":[2,3],"l":[1,2],"c":[2,3],"ma20":[null,2.5],"ma60":[null,null]}"#;
        let mut c = build("kline", p).unwrap();
        assert_eq!(c.height, KLINE_H);
        let f = c.render();
        assert_eq!(f.panes.len(), 1);
        let tx = texts(&f);
        assert!(tx.iter().any(|t| t == "MA20") && !tx.iter().any(|t| t == "MA60"));
    }

    #[test]
    fn 籌碼一格一個_pane() {
        let p = r#"{"t":["2024-01-02","2024-01-03"],"panels":[
            {"title":"外資","style":"bar","v":[100,-50]},{"title":"融資","v":[1,2]},{"title":"大戶%","v":[40,41]}]}"#;
        let mut c = build("chips", p).unwrap();
        assert_eq!(c.height, 3.0 * CHIPS_PANE);
        let f = c.render();
        assert_eq!(f.panes.len(), 3);
        assert_eq!(f.separators.len(), 2);
        assert!(rects(&f, UP) >= 1 && rects(&f, DOWN) >= 1);
    }

    #[test]
    fn 產業集中度_只標換產業那根() {
        let p = r#"{"t":["2024-01-02","2024-01-03","2024-01-04"],"pct":[30,55,60],
            "warn":[false,true,true],"labels":["半導體",null,"航運"]}"#;
        let mut c = build("sector", p).unwrap();
        let f = c.render();
        let tx = texts(&f);
        assert!(tx.iter().any(|t| t == "半導體") && tx.iter().any(|t| t == "航運"));
        assert!(tx.iter().any(|t| t.ends_with('%')), "{tx:?}");
        assert!(rects(&f, UP) >= 2);
    }

    #[test]
    fn 看不懂的不畫() {
        assert!(build("kline", "不是 JSON").is_none());
        assert!(build("pie", r#"{"t":["2024-01-02"]}"#).is_none());
        assert!(build(
            "kline",
            r#"{"t":["2024-01-02"],"o":[1],"h":[1],"l":[1],"c":[null]}"#
        )
        .is_none());
        assert!(build("chips", r#"{"t":["2024-01-02"],"panels":[]}"#).is_none());
        assert!(build("kline", r#"{"t":["1/2"],"o":[1],"h":[1],"l":[1],"c":[1]}"#).is_none());
    }

    #[test]
    fn svg_的_id_每張不同() {
        let s = build("kline", KLINE).unwrap().svg(3);
        assert!(s.starts_with("<svg") && s.contains("id=\"w3c0\"") && s.contains("url(#w3c0)"));
        assert!(!s.contains("id=\"c0\""));
    }

    #[test]
    fn 中文字寬一個字級() {
        let w = |t: &str| EstMeasurer.measure(t, "12px sans-serif").width;
        assert!((w("量") - 12.0).abs() < 0.01);
        assert!((w("10") - 14.4).abs() < 0.01);
    }

    #[test]
    fn 量的刻度() {
        assert_eq!(volume_label(1.25e8), "1.2億");
        assert_eq!(volume_label(350_000.0), "35萬");
        assert_eq!(volume_label(900.0), "900");
        assert_eq!(volume_label(-12_345_678.9), "-1235萬");
        assert_eq!(volume_label(-0.4), "0");
    }
}
