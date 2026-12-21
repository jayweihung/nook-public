//! 清晰度檢查（L1 盤查提的）：吃任何一層的 Vec<Prim>，看每個字框有沒有超出那一層（「…」結尾的除外）、
//! 兩個字框疊在一起、字小於 11px、字的不透明度低於 0.85。App 的設定（字級 11、型態字錯開、膠囊只在價格軸）
//! 在三種寬度（860、1750、200）各畫一次。字寬照真的字型估：中文一字＝字級、其他 0.6 字級。
use common_chart::chart::{
    AxisPill, Bar, Chart, ChartOptions, Line, LineOptions, MarkerPosition, PillValue, SeriesMarker,
};
use common_chart::heatmap::Heatmap;
use common_chart::helpers::color::parse_color;
use common_chart::model::horz_scale_time::HorzTime;
use common_chart::render::markers::MarkerShape;
use common_chart::render::text::{TextMeasurer, TextMetrics};
use common_chart::render::{Prim, TextAlign, TextBaseline};
use common_chart::rrg::{Quadrant, Rrg, RrgOptions, RrgPoint, RrgSeries};
use common_chart::sankey::{ContribSector, ContribStock, Sankey};
use common_chart::treemap::{IndustryTile, Treemap};
use common_chart::waterfall::Waterfall;

/// 每種圖 App 實際會用到的最窄寬（K 線 4 宮格小格 200；sankey 只放在整排寬的那格；瀑布圖、熱力格、RRG、treemap 最窄放右欄）
const WIDTHS: [f64; 3] = [860.0, 1750.0, 200.0];
const NARROWEST_WIDE: f64 = 600.0;
const NARROWEST_SIDE: f64 = 360.0;
const MIN_PX: f64 = 11.0;
const MIN_ALPHA: f64 = 0.85;

/// 量字：中文一字＝字級、其他 0.6 字級（跟下面的字框同一套）
struct CjkMeasurer;
impl TextMeasurer for CjkMeasurer {
    fn measure(&self, text: &str, font: &str) -> TextMetrics {
        let px = font_px(font);
        TextMetrics {
            width: text_w(text, px),
            ascent: px * 0.75,
            descent: px * 0.25,
        }
    }
}

fn text_w(text: &str, px: f64) -> f64 {
    text.chars()
        .map(|c| if c.is_ascii() { 0.6 } else { 1.0 } * px)
        .sum()
}

fn font_px(font: &str) -> f64 {
    font.split_whitespace()
        .find_map(|w| w.strip_suffix("px").and_then(|n| n.parse().ok()))
        .unwrap_or(10.0)
}

/// 字框 [左, 上, 右, 下]
fn text_box(
    text: &str,
    x: f64,
    y: f64,
    font: &str,
    align: TextAlign,
    base: TextBaseline,
) -> [f64; 4] {
    let px = font_px(font);
    let w = text_w(text, px);
    let left = match align {
        TextAlign::Start | TextAlign::Left => x,
        TextAlign::Right => x - w,
        TextAlign::Center => x - w / 2.0,
    };
    let top = match base {
        TextBaseline::Middle => y - px / 2.0,
        TextBaseline::Alphabetic => y - px * 0.8,
        TextBaseline::Bottom => y - px,
    };
    [left, top, left + w, top + px]
}

/// 一層的問題（空的＝沒問題）；`w`、`h` 是這一層的大小
fn lint(name: &str, prims: &[Prim], w: f64, h: f64) -> Vec<String> {
    let mut out = Vec::new();
    let mut boxes: Vec<(String, [f64; 4])> = Vec::new();
    for p in prims {
        let Prim::Text {
            text,
            x,
            y,
            font,
            color,
            align,
            baseline,
        } = p
        else {
            continue;
        };
        if text.trim().is_empty() {
            continue;
        }
        let px = font_px(font);
        if px < MIN_PX {
            out.push(format!("{name}「{text}」{px}px"));
        }
        if let Some(c) = parse_color(color) {
            if c[3] < MIN_ALPHA {
                out.push(format!("{name}「{text}」不透明度 {}", c[3]));
            }
        }
        let b = text_box(text, *x, *y, font, *align, *baseline);
        let tol = 0.5;
        if !text.ends_with('…') && (b[0] < -tol || b[2] > w + tol || b[1] < -tol || b[3] > h + tol)
        {
            out.push(format!("{name}「{text}」超出 {w}×{h}：{b:?}"));
        }
        for (t, q) in &boxes {
            let ov = |a0: f64, a1: f64, b0: f64, b1: f64| a1.min(b1) - a0.max(b0) > tol;
            if ov(b[0], b[2], q[0], q[2]) && ov(b[1], b[3], q[1], q[3]) {
                out.push(format!("{name}「{text}」和「{t}」疊在一起"));
            }
        }
        boxes.push((text.clone(), b));
    }
    out
}

fn day(i: usize) -> HorzTime {
    let base = common_chart::model::horz_scale_time::days_from_civil(2026, 1, 5);
    HorzTime::Timestamp((base + (i / 5 * 7 + i % 5) as i64) * 86400)
}

fn k_chart(w: f64) -> Vec<String> {
    let mut o = ChartOptions::quarktech(common_chart::chart::Theme::Dark);
    o.marker_text_spread = true;
    o.time_labels_inside = true;
    o.pills_in_axis = true;
    o.pills_min_ticks = 3;
    o.dropped_pills_in_pane = true;
    o.pill_font_size = 11.0;
    o.marker_text_background = Some("#131722".into());
    o.price_labels_inside = true;
    let h = (w * 0.5).clamp(200.0, 600.0);
    let mut c = Chart::new(o, Box::new(CjkMeasurer), w, h);
    let n = 120;
    let close = |i: usize| 100.0 + (i as f64 * 0.3).sin() * 8.0 + i as f64 * 0.1;
    c.set_data(
        (0..n)
            .map(|i| Bar {
                time: day(i),
                open: close(i) - 0.5,
                high: close(i) + 1.5,
                low: close(i) - 1.5,
                close: close(i),
                volume: 1000.0,
            })
            .collect(),
    );
    let ma = |k: usize, color: &str| Line {
        values: (0..n)
            .map(|i| (i + 1 >= k).then(|| (i + 1 - k..=i).map(close).sum::<f64>() / k as f64))
            .collect(),
        options: LineOptions::moving_average(color),
    };
    c.set_lines(vec![ma(5, "#9c27b0"), ma(20, "#2196f3"), ma(60, "#4caf50")]);
    c.set_markers(
        [100, 101, 110, 119]
            .iter()
            .map(|&i| SeriesMarker {
                time: day(i),
                position: if i % 2 == 0 {
                    MarkerPosition::AboveBar
                } else {
                    MarkerPosition::BelowBar
                },
                shape: MarkerShape::Circle,
                color: "#26a69a".into(),
                text: "光頭光腳".into(),
                size: 1.0,
            })
            .collect(),
    );
    let pill = |label: &str, v: PillValue| AxisPill {
        label: label.into(),
        color: "#787b86".into(),
        value: v,
        emphasis: false,
        outline_on: Some("#131722".into()),
        format: None,
    };
    c.set_axis_pills(vec![
        AxisPill {
            emphasis: true,
            outline_on: None,
            ..pill("現價", PillValue::Close)
        },
        pill("52週高", PillValue::Fixed(115.0)),
        pill("壓力×2", PillValue::Fixed(112.0)),
        pill("支撐×1", PillValue::Fixed(104.0)),
    ]);
    c.fit_content();
    let f = c.render();
    let l = f.layout;
    let mut v = lint("K 線圖區", &f.pane, l.pane_width, l.pane_height);
    v.extend(lint(
        "價格軸",
        &f.price_axis,
        l.price_axis_width,
        l.pane_height,
    ));
    v.extend(lint(
        "時間軸",
        &f.time_axis,
        l.pane_width,
        l.time_axis_height,
    ));
    v.extend(lint(
        "膠囊",
        &f.overlay,
        l.pane_width + l.price_axis_width,
        l.pane_height,
    ));
    v
}

fn sectors() -> Vec<ContribSector> {
    [
        ("半導體", 80.0),
        ("電子零組件", 14.0),
        ("金融保險", -12.4),
        ("電腦及週邊設備", -4.75),
        ("航運", 3.2),
        ("塑膠", -2.1),
    ]
    .iter()
    .map(|&(n, p)| ContribSector {
        industry: n.into(),
        points: p,
        count: 3,
    })
    .collect()
}

fn others(w: f64) -> Vec<String> {
    let (wide, w) = (w.max(NARROWEST_WIDE), w.max(NARROWEST_SIDE));
    let h = (w * 0.6).clamp(200.0, 500.0);
    let mut v = Vec::new();
    let tails = |q: Quadrant, r: f64, m: f64| {
        (0..5)
            .map(|d| RrgPoint {
                date: format!("2026-11-{:02}", 24 + d),
                ratio: r + d as f64 * 0.3,
                momentum: m - d as f64 * 0.2,
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(move |p| (q, p))
    };
    let series: Vec<RrgSeries> = [
        ("半導體", Quadrant::Leading, 104.0, 102.0),
        ("航運", Quadrant::Lagging, 96.0, 97.0),
        ("金融保險", Quadrant::Improving, 98.0, 103.0),
        ("塑膠", Quadrant::Weakening, 102.5, 98.0),
    ]
    .iter()
    .map(|&(n, q, r, m)| RrgSeries {
        name: n.into(),
        quadrant: q,
        tail: tails(q, r, m).map(|(_, p)| p).collect(),
    })
    .collect();
    let mut ro = RrgOptions::quarktech(true, w);
    ro.font_size = 11.0;
    ro.focus = true;
    let rrg = Rrg {
        options: ro.clone(),
        series: series.clone(),
    };
    v.extend(lint("RRG", &rrg.render(None), w, ro.height));

    let mut hm = Heatmap::rotation(true, w, h, &series);
    hm.options.y_font_size = 11.0;
    hm.options.show_legend = true;
    hm.options.x_font_size = hm.options.x_font_size.max(11.0);
    v.extend(lint("輪動熱力格", &hm.render(), w, h));

    let movers: Vec<ContribStock> = [
        ("2330", "台積電", "半導體", 60.0),
        ("2317", "鴻海", "電子零組件", 9.0),
        ("2882", "國泰金", "金融保險", -5.0),
    ]
    .iter()
    .map(|&(s, n, i, p)| ContribStock {
        symbol: s.into(),
        name: n.into(),
        industry: i.into(),
        points: p,
    })
    .collect();
    let hw = (wide * 0.6).clamp(200.0, 500.0);
    let mut sk = Sankey::contribution(true, wide, hw, &sectors(), &movers, None);
    sk.options.font_size = 11.0;
    v.extend(lint("貢獻傳導", &sk.render(), wide, hw));

    let wf = Waterfall::contribution(true, w, h, &sectors(), 20000.0, 20078.0);
    v.extend(lint("瀑布圖", &wf.render(), w, h));

    let tiles: Vec<IndustryTile> = sectors()
        .iter()
        .map(|s| IndustryTile {
            name: s.industry.clone(),
            volume: s.points.abs() + 5.0,
            metric: Some(s.points),
        })
        .collect();
    let tm = Treemap::industries(true, w, h, &tiles, "毛利率", "%", 1, Some("其他"));
    v.extend(lint("產業 treemap", &tm.render(&CjkMeasurer), w, h));
    v
}

#[test]
fn all_charts_legible_at_three_widths() {
    let mut bad = Vec::new();
    for w in WIDTHS {
        for p in k_chart(w).into_iter().chain(others(w)) {
            bad.push(format!("寬 {w}：{p}"));
        }
    }
    assert!(bad.is_empty(), "{} 個問題：\n{}", bad.len(), bad.join("\n"));
}
