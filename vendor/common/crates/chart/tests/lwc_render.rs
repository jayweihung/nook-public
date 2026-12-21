//! 對照 tools/lwc-oracle/cases/render.ts：圖區、價格軸、時間軸畫出的圖形。
use common_chart::chart::{
    AreaFill, Bar, BaselineStyle, Chart, ChartOptions, Drawing, DrawingKind, DrawingPoint,
    DrawingStyle, Histogram, HistogramOptions, Line, LineOptions, MarkerPosition, MarkerShape,
    OverlayScale, PriceLine, SeriesMarker, Source, Theme, VolumeOptions,
};
use common_chart::formatters::Formatter;
use common_chart::helpers::js::to_fixed;
use common_chart::model::horz_scale_time::{
    HorzTime, Locale, TickMarkFormatter, TickMarkType, TimeFormatter,
};
use common_chart::render::text::FixedWidthMeasurer;
use common_chart::render::LineStyle;
use common_chart::render::{Gradient, PathOp, Prim};
use common_chart::stack::{ChartStack, StackFrame};
use serde_json::Value;
use std::sync::Arc;

const EPS: f64 = 1e-9;

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < EPS
}

fn path_eq(got: &[PathOp], want: &Value) -> bool {
    let want = want.as_array().unwrap();
    got.len() == want.len()
        && got.iter().zip(want).all(|(g, w)| {
            let w = w.as_array().unwrap();
            match (g, w[0].as_str().unwrap()) {
                (PathOp::MoveTo(x, y), "M") | (PathOp::LineTo(x, y), "L") => {
                    close(*x, f(&w[1])) && close(*y, f(&w[2]))
                }
                (PathOp::Arc(x, y, r, a0, a1, ccw), "A") => {
                    close(*x, f(&w[1]))
                        && close(*y, f(&w[2]))
                        && close(*r, f(&w[3]))
                        && close(*a0, f(&w[4]))
                        && close(*a1, f(&w[5]))
                        && *ccw == (w[6].as_i64().unwrap() == 1)
                }
                (PathOp::ArcTo(x1, y1, x2, y2, r), "AT") => {
                    close(*x1, f(&w[1]))
                        && close(*y1, f(&w[2]))
                        && close(*x2, f(&w[3]))
                        && close(*y2, f(&w[4]))
                        && close(*r, f(&w[5]))
                }
                (PathOp::RoundRect(x, y, rw, h, r), "RR") => {
                    close(*x, f(&w[1]))
                        && close(*y, f(&w[2]))
                        && close(*rw, f(&w[3]))
                        && close(*h, f(&w[4]))
                        && r.iter()
                            .zip(w[5].as_array().unwrap())
                            .all(|(a, b)| close(*a, f(b)))
                }
                (PathOp::Close, "Z") => true,
                (PathOp::Ellipse(x, y, rx, ry, rot, a0, a1, ccw), "E") => {
                    [x, y, rx, ry, rot, a0, a1]
                        .iter()
                        .zip(&w[1..8])
                        .all(|(g, w)| close(**g, f(w)))
                        && *ccw == (w[8].as_i64().unwrap() == 1)
                }
                _ => false,
            }
        })
}

fn gradient_eq(g: &Gradient, w: &Value) -> bool {
    let ws = w["stops"].as_array().unwrap();
    close(g.top, f(&w["top"]))
        && close(g.bottom, f(&w["bottom"]))
        && g.stops.len() == ws.len()
        && g.stops
            .iter()
            .zip(ws)
            .all(|((o, c), s)| close(*o, f(&s[0])) && c == s[1].as_str().unwrap())
}

thread_local! {
    /// 這個案例的像素比（css_font 用）
    static DPR: std::cell::Cell<f64> = const { std::cell::Cell::new(1.0) };
}

/// 答案的字級是 canvas 設的；Prim 的字級是 CSS px：乘當時的縮放（sx）、除以像素比
fn css_font(w: &Value) -> String {
    let font = w["font"].as_str().unwrap();
    let k = w.get("sx").map_or(1.0, f) / DPR.with(|d| d.get());
    let Some(end) = font.find("px") else {
        return font.into();
    };
    let start = font[..end].rfind(' ').map_or(0, |i| i + 1);
    let size: f64 = font[start..end].parse().unwrap();
    format!("{}{}{}", &font[..start], size * k, &font[end..])
}

fn prim_eq(g: &Prim, w: &Value) -> bool {
    // 矩形存成 ["r", x, y, w, h, 顏色]
    if let Some(a) = w.as_array() {
        return match g {
            Prim::Rect {
                x,
                y,
                w: rw,
                h,
                color,
            } => {
                close(*x, f(&a[1]))
                    && close(*y, f(&a[2]))
                    && close(*rw, f(&a[3]))
                    && close(*h, f(&a[4]))
                    && color == a[5].as_str().unwrap()
            }
            _ => false,
        };
    }
    match (g, w["k"].as_str().unwrap()) {
        (
            Prim::Rect {
                x,
                y,
                w: rw,
                h,
                color,
            },
            "rect",
        ) => {
            close(*x, f(&w["x"]))
                && close(*y, f(&w["y"]))
                && close(*rw, f(&w["w"]))
                && close(*h, f(&w["h"]))
                && color == w["c"].as_str().unwrap()
        }
        (
            Prim::Stroke {
                path,
                color,
                width,
                dash,
                cap,
            },
            "stroke",
        ) => {
            path_eq(path, &w["path"])
                && color == w["c"].as_str().unwrap()
                && close(*width, f(&w["w"]))
                && dash.len() == w["dash"].as_array().unwrap().len()
                && dash
                    .iter()
                    .zip(w["dash"].as_array().unwrap())
                    .all(|(a, b)| close(*a, f(b)))
                && cap.as_str() == w["cap"].as_str().unwrap()
        }
        (Prim::Clear { x, y, w: rw, h }, "clear") => {
            close(*x, f(&w["x"]))
                && close(*y, f(&w["y"]))
                && close(*rw, f(&w["w"]))
                && close(*h, f(&w["h"]))
        }
        (Prim::Fill { path, color }, "fill") => {
            path_eq(path, &w["path"]) && color == w["c"].as_str().unwrap()
        }
        (Prim::FillGradient { path, gradient }, "fillg") => {
            path_eq(path, &w["path"]) && gradient_eq(gradient, &w["g"])
        }
        (
            Prim::StrokeGradient {
                path,
                gradient,
                width,
                dash,
                cap,
            },
            "strokeg",
        ) => {
            path_eq(path, &w["path"])
                && gradient_eq(gradient, &w["g"])
                && close(*width, f(&w["w"]))
                && dash.len() == w["dash"].as_array().unwrap().len()
                && dash
                    .iter()
                    .zip(w["dash"].as_array().unwrap())
                    .all(|(a, b)| close(*a, f(b)))
                && cap.as_str() == w["cap"].as_str().unwrap()
        }
        (
            Prim::Text {
                text,
                x,
                y,
                font,
                color,
                align,
                baseline,
            },
            "text",
        ) => {
            text == w["t"].as_str().unwrap()
                && close(*x, f(&w["x"]))
                && close(*y, f(&w["y"]))
                && *font == css_font(w)
                && color == w["c"].as_str().unwrap()
                && align.as_str() == w["align"].as_str().unwrap()
                && baseline.as_str() == w["baseline"].as_str().unwrap()
        }
        _ => false,
    }
}

fn check_layer(name: &str, layer: &str, got: &[Prim], want: &Value) {
    let want = want["prims"].as_array().unwrap();
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        assert!(
            prim_eq(g, w),
            "{name} {layer}: 第 {i} 個圖形不同\n  got  {g:?}\n  want {w}"
        );
    }
    assert_eq!(got.len(), want.len(), "{name} {layer}: 圖形數量");
}

/// 網站 frontend utils/format.ts 的 formatAxisCN（render.ts 同）
fn format_axis_cn(n: f64) -> String {
    let abs = n.abs();
    if abs >= 1e8 {
        return format!("{}億", to_fixed(n / 1e8, if abs >= 1e9 { 0 } else { 1 }));
    }
    if abs >= 1e4 {
        return format!("{}萬", to_fixed(n / 1e4, if abs >= 1e5 { 0 } else { 1 }));
    }
    // toLocaleString('en-US', { maximumFractionDigits: 0 })：四捨五入、千分位逗號
    let digits = format!("{}", n.abs().round() as u64);
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0.0 && n.round() != 0.0 {
        format!("-{out}")
    } else {
        out
    }
}

/// render.ts 的 FORMATS（副圖自訂格式）
fn custom_format(inp: &Value) -> Option<Formatter> {
    match inp.get("format")?.as_str()? {
        "cn" => Some(Formatter::custom(1.0, format_axis_cn)),
        "pct" => Some(Formatter::custom(0.001, |v| format!("{}%", to_fixed(v, 2)))),
        "percent" => Some(Formatter::percentage(100)),
        "price" => Some(Formatter::price(2, 0.01)),
        other => panic!("unknown format {other}"),
    }
}

/// lightweight-charts 的 LineStyle 數字
fn line_style(v: &Value) -> LineStyle {
    match v.as_u64().unwrap() {
        0 => LineStyle::Solid,
        1 => LineStyle::Dotted,
        2 => LineStyle::Dashed,
        3 => LineStyle::LargeDashed,
        4 => LineStyle::SparseDotted,
        other => panic!("unknown line style {other}"),
    }
}

/// render.ts 的 priceLines（沒給的照 priceLineOptionsDefaults）
fn price_line(l: &Value) -> PriceLine {
    let d = PriceLine::default();
    let text = |k: &str, def: String| l.get(k).and_then(Value::as_str).map_or(def, Into::into);
    let flag = |k: &str, def: bool| l.get(k).and_then(Value::as_bool).unwrap_or(def);
    PriceLine {
        price: f(&l["price"]),
        color: text("color", d.color),
        line_width: l.get("lineWidth").map_or(d.line_width, f),
        line_style: l.get("lineStyle").map_or(d.line_style, line_style),
        line_visible: flag("lineVisible", d.line_visible),
        axis_label_visible: flag("axisLabelVisible", d.axis_label_visible),
        title: text("title", d.title),
        axis_label_color: text("axisLabelColor", d.axis_label_color),
        axis_label_text_color: text("axisLabelTextColor", d.axis_label_text_color),
        autoscale: flag("autoscale", d.autoscale),
        series: match l.get("on").and_then(Value::as_str) {
            Some(on) => {
                let i = on[1..].parse().unwrap();
                if on.starts_with('h') {
                    Source::Histogram(i)
                } else {
                    Source::Line(i)
                }
            }
            None => Source::Candles,
        },
    }
}

/// createSeriesMarkers 的一個標記；time 是 'YYYY-MM-DD' 或秒
fn marker(m: &Value) -> SeriesMarker {
    SeriesMarker {
        time: match &m["time"] {
            Value::String(s) => HorzTime::parse_business_day(s).unwrap(),
            t => HorzTime::Timestamp(t.as_i64().unwrap()),
        },
        position: match m["position"].as_str().unwrap() {
            "aboveBar" => MarkerPosition::AboveBar,
            "belowBar" => MarkerPosition::BelowBar,
            "atPriceTop" => MarkerPosition::AtPriceTop(f(&m["price"])),
            "atPriceBottom" => MarkerPosition::AtPriceBottom(f(&m["price"])),
            "atPriceMiddle" => MarkerPosition::AtPriceMiddle(f(&m["price"])),
            _ => MarkerPosition::InBar,
        },
        shape: match m["shape"].as_str().unwrap() {
            "circle" => MarkerShape::Circle,
            "square" => MarkerShape::Square,
            "arrowUp" => MarkerShape::ArrowUp,
            _ => MarkerShape::ArrowDown,
        },
        color: m["color"].as_str().unwrap().into(),
        text: m["text"].as_str().unwrap_or("").into(),
        size: m.get("size").map(f).unwrap_or(1.0),
    }
}

/// 網站存的畫線（render.ts 換成 { time, price } 之後的樣子）
fn drawing(d: &Value) -> Drawing {
    let st = &d["style"];
    Drawing {
        kind: DrawingKind::from_site(d["type"].as_str().unwrap()).unwrap(),
        points: d["points"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| DrawingPoint {
                time: p["time"].as_str().unwrap().into(),
                price: f(&p["price"]),
            })
            .collect(),
        style: DrawingStyle {
            color: st["color"].as_str().unwrap().into(),
            line_width: f(&st["lineWidth"]),
            dashed: st["lineStyle"] == "dashed",
            text: st["text"].as_str().map(Into::into),
        },
    }
}

/// 自訂名字的疊加價格軸（render.ts 的 overlay）
fn overlay(v: &Value) -> Option<OverlayScale> {
    v.get("overlay").map(|o| OverlayScale {
        id: o["id"].as_str().unwrap().into(),
        margin_top: f(&o["top"]),
        margin_bottom: f(&o["bottom"]),
    })
}

fn flag(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}

fn chart_locale(inp: &Value) -> Locale {
    if inp["locale"] == "zh-TW" {
        Locale::ZhTw
    } else {
        Locale::EnUs
    }
}

/// K 棒存成 [time, open, high, low, close, volume]；time 是 'YYYY-MM-DD' 或秒
fn bar(b: &Value) -> Bar {
    Bar {
        time: match &b[0] {
            Value::String(s) => HorzTime::parse_business_day(s).unwrap(),
            t => HorzTime::Timestamp(t.as_i64().unwrap()),
        },
        open: f(&b[1]),
        high: f(&b[2]),
        low: f(&b[3]),
        close: f(&b[4]),
        volume: f(&b[5]),
    }
}

/// 滑鼠操作（render.ts 的 doMouse）
fn mouse(chart: &mut Chart, m: &Value) {
    match m["op"].as_str().unwrap() {
        "wheel" => chart.wheel(f(&m["x"]), f(&m["dx"]), f(&m["dy"])),
        "pinch" => {
            chart.pinch_start();
            for sc in m["scales"].as_array().unwrap() {
                chart.pinch(f(&m["x"]), f(sc));
            }
        }
        "paneDrag" => {
            chart.pane_drag_start(f(&m["from"][0]), f(&m["from"][1]));
            chart.pane_drag_move(f(&m["to"][0]), f(&m["to"][1]));
            chart.pane_drag_end();
        }
        "priceAxisDrag" if m["left"] == true => {
            chart.left_axis_drag_start(f(&m["from"]));
            chart.left_axis_drag_move(f(&m["to"]));
            chart.left_axis_drag_end();
        }
        "priceAxisDrag" => {
            chart.price_axis_drag_start(f(&m["from"]));
            chart.price_axis_drag_move(f(&m["to"]));
            chart.price_axis_drag_end();
        }
        "timeAxisDrag" => {
            chart.time_axis_drag_start(f(&m["from"]));
            chart.time_axis_drag_move(f(&m["to"]));
            chart.time_axis_drag_end();
        }
        "resetPrice" if m["left"] == true => chart.reset_left_price_scale(),
        "resetPrice" => chart.reset_price_scale(),
        "resetTime" => chart.reset_time_scale(),
        other => panic!("unknown mouse op {other}"),
    }
}

#[test]
fn render_matches_lightweight_charts() {
    let data: Value = serde_json::from_str(include_str!("fixtures/render.json")).unwrap();
    for case in data["cases"].as_array().unwrap() {
        let inp = &case["input"];
        let name = inp["name"].as_str().unwrap();
        let mut opts = match inp.get("site").and_then(Value::as_str) {
            Some("dark") => ChartOptions::quarktech(Theme::Dark),
            Some("light") => ChartOptions::quarktech(Theme::Light),
            _ => ChartOptions::default(),
        };
        opts.time_scale.month_on_first_tick = false;
        let has_volume = inp.get("volume").and_then(Value::as_bool).unwrap_or(false);
        if !has_volume {
            opts.volume = None;
        } else if opts.volume.is_none() {
            // 沒有 site 的成交量：跟開盤比、半透明（render.ts 同）
            opts.volume = Some(VolumeOptions {
                up_color: "rgba(239, 83, 80, 0.5)".into(),
                down_color: "rgba(38, 166, 154, 0.5)".into(),
                flat_color: None,
                scale_margin_top: 0.8,
                scale_margin_bottom: 0.0,
            });
        }
        opts.locale = chart_locale(inp);
        quarterly(&mut opts, inp);
        if let Some(v) = inp.get("timeVisible").and_then(Value::as_bool) {
            opts.time_scale.time_visible = v;
        }
        if inp
            .get("fixEdges")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            opts.time_scale.fix_left_edge = true;
            opts.time_scale.fix_right_edge = true;
        }
        let dpr = inp.get("dpr").map(f).unwrap_or(1.0);
        opts.pixel_ratio = dpr;
        DPR.with(|d| d.set(dpr));
        if inp.get("timeAxisVisible") == Some(&Value::Bool(false)) {
            opts.time_scale.visible = false;
        }
        if let Some(w) = inp.get("minWidth") {
            opts.right_price_scale.minimum_width = f(w);
        }
        if let Some(bs) = inp.get("barSpacing") {
            opts.time_scale.bar_spacing = f(bs);
        }
        // App 比較圖：右軸百分比模式（render.ts 的 compare 已經把 panel 設成 true）
        if flag(inp, "compare") {
            opts.right_price_scale.mode =
                common_chart::model::price_scale::PriceScaleMode::Percentage;
        }
        if flag(inp, "leftScale") {
            opts.left_price_scale.visible = true;
            if inp.get("site").is_some() {
                opts.left_price_scale.border_color = opts.right_price_scale.border_color.clone();
            }
        }
        let mut chart = Chart::new(
            opts,
            Box::new(FixedWidthMeasurer),
            f(&inp["width"]),
            f(&inp["height"]),
        );
        let bars: Vec<Bar> = inp["bars"].as_array().unwrap().iter().map(bar).collect();
        let main_bars = bars.clone();
        if inp.get("panel").and_then(Value::as_bool).unwrap_or(false) {
            // 副圖：沒有 K 棒，時間點、直方圖、線
            chart.set_times(bars.iter().map(|b| b.time).collect());
            chart.set_histograms(
                inp["histograms"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|h| Histogram {
                        values: h["values"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(Value::as_f64)
                            .collect(),
                        colors: h
                            .get("colors")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .map(|c| c.as_str().map(String::from))
                            .collect(),
                        options: HistogramOptions {
                            color: h["color"].as_str().unwrap().into(),
                            base: 0.0,
                            price_format: custom_format(inp).unwrap_or(Formatter::volume(2)),
                            last_value_visible: flag(h, "last"),
                            price_line_visible: flag(h, "priceLine"),
                            title: h["title"].as_str().unwrap_or("").into(),
                            left_scale: flag(h, "left"),
                            overlay_scale: overlay(h),
                        },
                    })
                    .collect(),
            );
        } else if let Some(ws) = inp.get("whitespace").and_then(Value::as_array) {
            let after = ws
                .iter()
                .map(|t| HorzTime::Timestamp(t.as_i64().unwrap()))
                .collect();
            chart.set_data_with_whitespace(bars, after);
        } else {
            chart.set_data(bars);
        }
        if let Some(lines) = inp.get("lines").and_then(Value::as_array) {
            chart.set_lines(
                lines
                    .iter()
                    .map(|l| Line {
                        values: l["values"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(Value::as_f64)
                            .collect(),
                        options: LineOptions {
                            width: f(&l["width"]),
                            style: match l["style"].as_u64().unwrap() {
                                1 => LineStyle::Dotted,
                                2 => LineStyle::Dashed,
                                _ => LineStyle::Solid,
                            },
                            crosshair_marker_visible: l["marker"].as_bool().unwrap(),
                            price_format: if flag(l, "volume") {
                                Formatter::volume(2)
                            } else {
                                custom_format(inp).unwrap_or(Formatter::price(2, 0.01))
                            },
                            volume_scale: flag(l, "volume"),
                            point_markers_visible: flag(l, "points") || l["points"].is_number(),
                            point_markers_radius: l["points"].as_f64(),
                            last_value_visible: flag(l, "last"),
                            price_line_visible: flag(l, "priceLine"),
                            title: l["title"].as_str().unwrap_or("").into(),
                            left_scale: flag(l, "left"),
                            overlay_scale: overlay(l),
                            baseline: l.get("baseline").map(|b| BaselineStyle {
                                base_value: f(&b["base"]),
                                ..Default::default()
                            }),
                            area: l.get("area").map(|a| AreaFill {
                                top_color: a[0].as_str().unwrap().into(),
                                bottom_color: a[1].as_str().unwrap().into(),
                                invert: a.get(2).and_then(|v| v.as_bool()).unwrap_or(false),
                            }),
                            point_colors: l["colors"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .map(|c| c.as_str().map(String::from))
                                .collect(),
                            steps: flag(l, "steps"),
                            ..LineOptions::moving_average(l["color"].as_str().unwrap())
                        },
                    })
                    .collect(),
            );
        }
        if let Some(ms) = inp.get("markers").and_then(Value::as_array) {
            chart.set_markers(ms.iter().map(marker).collect());
        }
        if let Some(ds) = inp.get("drawings").and_then(Value::as_array) {
            chart.set_drawings(ds.iter().map(drawing).collect());
        }
        if let Some(pls) = inp.get("priceLines").and_then(Value::as_array) {
            chart.set_price_lines(pls.iter().map(price_line).collect());
        }
        if flag(inp, "fit") {
            chart.fit_content();
        }
        if let Some(s) = inp.get("scroll") {
            chart.scroll_to_position(f(s));
        }

        let mut frame = chart.render();
        if let Some(sync) = inp.get("sync") {
            // 主圖（網站深色＋量）做滑鼠操作，可見邏輯範圍套到副圖
            let mut main_opts = ChartOptions::quarktech(Theme::Dark);
            main_opts.locale = chart_locale(inp);
            if let Some(w) = inp.get("minWidth") {
                main_opts.right_price_scale.minimum_width = f(w);
            }
            let mut main = Chart::new(
                main_opts,
                Box::new(FixedWidthMeasurer),
                f(&inp["width"]),
                f(&sync["height"]),
            );
            main.set_data(main_bars);
            main.render();
            for m in sync["mouse"].as_array().unwrap() {
                mouse(&mut main, m);
                main.render();
            }
            let (from, to) = main.time_scale().visible_logical_range().unwrap();
            let want = &case["syncRange"];
            assert!(
                close(from, f(&want[0])) && close(to, f(&want[1])),
                "{name}: 主圖範圍 {from}..{to} vs {want}"
            );
            chart.set_visible_logical_range(from, to);
            frame = chart.render();
        }
        for m in inp
            .get("mouse")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            mouse(&mut chart, m);
            frame = chart.render();
        }
        if let Some(updates) = inp.get("updates").and_then(Value::as_array) {
            for b in updates {
                chart.update(bar(b));
                frame = chart.render();
            }
        }
        if let Some(t) = inp.get("crosshairTime").and_then(Value::as_str) {
            chart.set_crosshair_time(HorzTime::parse_business_day(t).unwrap());
            frame = chart.render();
        }
        if let Some(c) = inp.get("crosshair") {
            chart.set_crosshair_position(f(&c[0]), f(&c[1]));
            frame = chart.render();
        }
        let l = frame.layout;
        assert_eq!(
            (
                l.pane_width,
                l.pane_height,
                l.price_axis_width,
                l.time_axis_height
            ),
            (
                f(&case["paneWidth"]),
                f(&case["paneHeight"]),
                // 畫布是 bitmap 大小（CSS 像素 × pixel ratio）
                (f(&case["priceAxis"]["width"]) / dpr).round(),
                (f(&case["timeAxis"]["height"]) / dpr).round()
            ),
            "{name}: 版面"
        );
        assert!(
            (chart.time_scale().bar_spacing() - f(&case["barSpacing"])).abs() < EPS,
            "{name}: barSpacing {} vs {}",
            chart.time_scale().bar_spacing(),
            case["barSpacing"]
        );
        assert!(
            (chart.time_scale().right_offset() - f(&case["rightOffset"])).abs() < EPS,
            "{name}: rightOffset {} vs {}",
            chart.time_scale().right_offset(),
            case["rightOffset"]
        );
        check_layer(name, "圖區", &frame.pane, &case["pane"]);
        check_layer(name, "價格軸", &frame.price_axis, &case["priceAxis"]);
        check_layer(name, "時間軸", &frame.time_axis, &case["timeAxis"]);
        check_layer(name, "圖區上層", &frame.pane_top, &case["paneTop"]);
        check_layer(
            name,
            "價格軸上層",
            &frame.price_axis_top,
            &case["priceAxisTop"],
        );
        check_layer(
            name,
            "時間軸上層",
            &frame.time_axis_top,
            &case["timeAxisTop"],
        );
        // 左側價格軸（沒開時 lightweight-charts 沒有這個畫布）
        assert_eq!(
            l.left_axis_width,
            case.get("leftAxisWidth").map_or(0.0, f),
            "{name}: 左軸寬"
        );
        if l.left_axis_width > 0.0 {
            check_layer(name, "左軸", &frame.left_axis, &case["leftAxis"]);
            check_layer(name, "左軸上層", &frame.left_axis_top, &case["leftAxisTop"]);
        } else {
            assert!(frame.left_axis.is_empty() && frame.left_axis_top.is_empty());
        }
        // 畫線：滑鼠位置換成網站存的點（mouseToPoint）
        for (xy, want) in inp["picks"]
            .as_array()
            .into_iter()
            .flatten()
            .zip(case["picks"].as_array().into_iter().flatten())
        {
            let got = chart.drawing_point_at(f(&xy[0]), f(&xy[1]));
            match want["time"].as_str() {
                None => assert_eq!(got, None, "{name}: pick {xy}"),
                Some(t) => {
                    let got = got.unwrap_or_else(|| panic!("{name}: pick {xy} 沒有點"));
                    assert_eq!(got.time, t, "{name}: pick {xy} 時間");
                    let p = f(&want["price"]);
                    assert!(
                        (got.price - p).abs() < 1e-9 * p.abs().max(1.0),
                        "{name}: pick {xy} 價格 {} vs {p}",
                        got.price
                    );
                }
            }
        }
        // render_cursor() 跟 render() 的上層要一樣
        let cur = chart.render_cursor();
        assert_eq!(
            (
                &cur.pane_top,
                &cur.price_axis_top,
                &cur.time_axis_top,
                &cur.left_axis_top
            ),
            (
                &frame.pane_top,
                &frame.price_axis_top,
                &frame.time_axis_top,
                &frame.left_axis_top
            ),
            "{name}: render_cursor"
        );
    }
}

/// hovered()：十字線在第幾根就回那根的 K 棒和線值（資料在這裡造，x 照 indexToCoordinate 的公式手算）
#[test]
fn hovered_bar_follows_crosshair() {
    use common_chart::render::text::FixedWidthMeasurer;
    let bars: Vec<Bar> = (0..10)
        .map(|i| Bar {
            time: HorzTime::Timestamp(1_700_000_000 + i * 60),
            open: 10.0 + i as f64,
            high: 12.0 + i as f64,
            low: 9.0 + i as f64,
            close: 11.0 + i as f64,
            volume: 100.0,
        })
        .collect();
    let mut chart = Chart::new(
        ChartOptions::default(),
        Box::new(FixedWidthMeasurer),
        400.0,
        300.0,
    );
    chart.set_data(bars.clone());
    chart.set_lines(vec![Line {
        values: (0..10).map(|i| (i >= 3).then_some(i as f64)).collect(),
        options: LineOptions::moving_average("#000"),
    }]);
    chart.render();
    assert_eq!(chart.hovered(), None);
    // 最後一根在右邊：barSpacing 6，最右根中心在 pane 寬 - 0.5*6 - 1
    let x = chart.layout().pane_width - 4.0;
    chart.set_crosshair_position(x, 50.0);
    let h = chart.hovered().unwrap();
    assert_eq!(
        (h.index, h.bar, h.lines.clone()),
        (9, Some(bars[9]), vec![Some(9.0)])
    );
    chart.set_crosshair_position(x - 6.0 * 8.0, 50.0);
    assert_eq!(chart.hovered().unwrap().lines, vec![None]);
    chart.clear_crosshair();
    assert_eq!(chart.hovered(), None);
}

/// panes.ts 的主圖／副圖設定（render_matches_lightweight_charts 同樣的對應）
fn pane_options(inp: &Value, volume: bool) -> ChartOptions {
    let mut opts = match inp.get("site").and_then(Value::as_str) {
        Some("dark") => ChartOptions::quarktech(Theme::Dark),
        _ => ChartOptions::default(),
    };
    opts.time_scale.month_on_first_tick = false;
    if !volume {
        opts.volume = None;
    } else if opts.volume.is_none() {
        opts.volume = Some(VolumeOptions {
            up_color: "rgba(239, 83, 80, 0.5)".into(),
            down_color: "rgba(38, 166, 154, 0.5)".into(),
            flat_color: None,
            scale_margin_top: 0.8,
            scale_margin_bottom: 0.0,
        });
    }
    opts.locale = chart_locale(inp);
    opts.pixel_ratio = inp.get("dpr").map(f).unwrap_or(1.0);
    DPR.with(|d| d.set(opts.pixel_ratio));
    quarterly(&mut opts, inp);
    opts
}

fn values(v: &Value) -> Vec<Option<f64>> {
    v.as_array().unwrap().iter().map(Value::as_f64).collect()
}

fn build_stack(inp: &Value) -> ChartStack {
    let (w, h) = (f(&inp["width"]), f(&inp["height"]));
    let bars: Vec<Bar> = inp["bars"].as_array().unwrap().iter().map(bar).collect();
    let times: Vec<HorzTime> = bars.iter().map(|b| b.time).collect();
    let has_volume = inp.get("volume").and_then(Value::as_bool).unwrap_or(false);
    let mut main = Chart::new(
        pane_options(inp, has_volume),
        Box::new(FixedWidthMeasurer),
        w,
        h,
    );
    main.set_data(bars);
    let mut stack = ChartStack::new(main, w, h);
    if let Some(s) = inp.get("mainStretch") {
        stack.set_stretch(0, f(s));
    }
    for p in inp["panes"].as_array().unwrap() {
        let mut c = Chart::new(pane_options(inp, false), Box::new(FixedWidthMeasurer), w, h);
        c.set_times(times.clone());
        c.set_histograms(
            p.get("histograms")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|h| Histogram {
                    values: values(&h["values"]),
                    colors: Vec::new(),
                    options: HistogramOptions {
                        color: h["color"].as_str().unwrap().into(),
                        price_format: Formatter::price(2, 0.01),
                        ..Default::default()
                    },
                })
                .collect(),
        );
        c.set_lines(
            p.get("lines")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|l| Line {
                    values: values(&l["values"]),
                    options: LineOptions {
                        width: f(&l["width"]),
                        style: line_style(&l["style"]),
                        ..LineOptions::moving_average(l["color"].as_str().unwrap())
                    },
                })
                .collect(),
        );
        stack.add_pane(c, p.get("stretch").map(f).unwrap_or(1.0));
    }
    stack
}

/// pane 內的 y → stack 的 y
fn stack_y(frame: &StackFrame, pane: &Value, y: &Value) -> f64 {
    frame.panes[pane.as_u64().unwrap() as usize].top + f(y)
}

#[test]
fn panes_match_lightweight_charts() {
    let data: Value = serde_json::from_str(include_str!("fixtures/panes.json")).unwrap();
    for case in data["cases"].as_array().unwrap() {
        let inp = &case["input"];
        let name = inp["name"].as_str().unwrap();
        let mut stack = build_stack(inp);
        let mut frame = stack.render();
        for m in inp
            .get("mouse")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            match m["op"].as_str().unwrap() {
                "wheel" => stack.wheel(f(&m["x"]), f(&m["dx"]), f(&m["dy"])),
                "paneDrag" => {
                    let k = m["pane"].as_u64().unwrap() as usize;
                    stack.pane_drag_start(
                        f(&m["from"][0]),
                        stack_y(&frame, &m["pane"], &m["from"][1]),
                    );
                    stack.pane_drag_move(
                        k,
                        f(&m["to"][0]),
                        stack_y(&frame, &m["pane"], &m["to"][1]),
                    );
                    stack.pane_drag_end(k);
                }
                "priceAxisDrag" => {
                    let k = stack.price_axis_drag_start(stack_y(&frame, &m["pane"], &m["from"]));
                    assert_eq!(
                        k as u64,
                        m["pane"].as_u64().unwrap(),
                        "{name}: 價格軸拖曳的 pane"
                    );
                    stack.price_axis_drag_move(k, stack_y(&frame, &m["pane"], &m["to"]));
                    stack.price_axis_drag_end(k);
                }
                "timeAxisDrag" => {
                    stack.time_axis_drag_start(f(&m["from"]));
                    stack.time_axis_drag_move(f(&m["to"]));
                    stack.time_axis_drag_end();
                }
                other => panic!("unknown mouse op {other}"),
            }
            frame = stack.render();
        }
        if let Some(c) = inp.get("crosshair") {
            stack.set_crosshair_position(f(&c["x"]), stack_y(&frame, &c["pane"], &c["y"]));
            frame = stack.render();
            assert_eq!(
                stack.crosshair_pane(),
                c["pane"].as_u64().map(|k| k as usize),
                "{name}: 十字線的 pane"
            );
        }
        let dpr = inp.get("dpr").map(f).unwrap_or(1.0);
        let want = case["panes"].as_array().unwrap();
        assert_eq!(frame.panes.len(), want.len(), "{name}: pane 數");
        let ts = stack.pane(0).time_scale();
        assert!(
            (ts.bar_spacing() - f(&case["barSpacing"])).abs() < EPS
                && (ts.right_offset() - f(&case["rightOffset"])).abs() < EPS,
            "{name}: barSpacing {} rightOffset {} vs {} {}",
            ts.bar_spacing(),
            ts.right_offset(),
            case["barSpacing"],
            case["rightOffset"]
        );
        let mut top = 0.0;
        let cursor = stack.render_cursor();
        for (k, (p, wp)) in frame.panes.iter().zip(want).enumerate() {
            let l = p.frame.layout;
            let n = format!("{name} pane {k}");
            assert_eq!(
                (l.pane_width, l.pane_height, l.price_axis_width, p.top),
                (
                    f(&case["paneWidth"]),
                    f(&wp["height"]),
                    f(&case["priceAxisWidth"]),
                    top
                ),
                "{n}: 版面"
            );
            top += l.pane_height + 1.0;
            // 每個 pane 的時間軸狀態一樣
            assert_eq!(
                stack.pane(k).time_scale().visible_logical_range(),
                ts.visible_logical_range(),
                "{n}: 時間軸"
            );
            check_layer(&n, "圖區", &p.frame.pane, &wp["pane"]);
            check_layer(&n, "價格軸", &p.frame.price_axis, &wp["priceAxis"]);
            check_layer(&n, "圖區上層", &p.frame.pane_top, &wp["paneTop"]);
            check_layer(
                &n,
                "價格軸上層",
                &p.frame.price_axis_top,
                &wp["priceAxisTop"],
            );
            let last = k == want.len() - 1;
            if last {
                assert_eq!(
                    l.time_axis_height,
                    (f(&case["timeAxis"]["height"]) / dpr).round(),
                    "{n}: 時間軸高"
                );
                check_layer(&n, "時間軸", &p.frame.time_axis, &case["timeAxis"]);
                check_layer(
                    &n,
                    "時間軸上層",
                    &p.frame.time_axis_top,
                    &case["timeAxisTop"],
                );
            } else {
                assert!(
                    l.time_axis_height == 0.0 && p.frame.time_axis.is_empty(),
                    "{n}: 不畫時間軸"
                );
            }
            assert_eq!(
                (
                    &cursor[k].pane_top,
                    &cursor[k].price_axis_top,
                    &cursor[k].time_axis_top
                ),
                (
                    &p.frame.pane_top,
                    &p.frame.price_axis_top,
                    &p.frame.time_axis_top
                ),
                "{n}: render_cursor"
            );
        }
        assert_eq!(
            frame.separators,
            frame.panes[1..]
                .iter()
                .map(|p| p.top - 1.0)
                .collect::<Vec<_>>(),
            "{name}: 分隔線"
        );
    }
}

/// 只有主圖的 stack 跟單張 Chart 畫得完全一樣（桌面把單張圖換成 stack 時畫面不能變）
#[test]
fn single_pane_stack_equals_chart() {
    let data: Value = serde_json::from_str(include_str!("fixtures/panes.json")).unwrap();
    let case = data["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["input"]["name"] == "panes-single")
        .unwrap();
    let inp = &case["input"];
    let mut stack = build_stack(inp);
    let mut chart = Chart::new(
        pane_options(inp, true),
        Box::new(FixedWidthMeasurer),
        f(&inp["width"]),
        f(&inp["height"]),
    );
    chart.set_data(inp["bars"].as_array().unwrap().iter().map(bar).collect());
    for (x, y) in [(None, None), (Some(300.3), Some(120.0))] {
        if let (Some(x), Some(y)) = (x, y) {
            stack.set_crosshair_position(x, y);
            chart.set_crosshair_position(x, y);
        }
        let s = stack.render();
        let c = chart.render();
        let p = &s.panes[0].frame;
        assert_eq!(s.panes.len(), 1);
        assert_eq!(p.layout, c.layout);
        for (a, b) in [
            (&p.pane, &c.pane),
            (&p.price_axis, &c.price_axis),
            (&p.time_axis, &c.time_axis),
            (&p.pane_top, &c.pane_top),
            (&p.price_axis_top, &c.price_axis_top),
            (&p.time_axis_top, &c.time_axis_top),
        ] {
            assert_eq!(a, b);
        }
    }
}

/// 網站 quarterlyTickMarkFormatter／quarterlyTimeFormatter（基本面季度圖）：年那格只寫年，其他「YYYY Qn」
fn quarterly(opts: &mut ChartOptions, inp: &Value) {
    if !flag(inp, "quarterly") {
        return;
    }
    let q = |t: &HorzTime, year_only: bool| match *t {
        HorzTime::BusinessDay { year, .. } if year_only => Some(year.to_string()),
        HorzTime::BusinessDay { year, month, .. } => Some(format!("{year} Q{}", month.div_ceil(3))),
        HorzTime::Timestamp(_) => None,
    };
    opts.time_scale.tick_mark_formatter = Some(TickMarkFormatter(Arc::new(move |t, ty| {
        q(t, ty == TickMarkType::Year)
    })));
    opts.time_formatter = Some(TimeFormatter(Arc::new(move |t| {
        q(t, false).unwrap_or_default()
    })));
}
