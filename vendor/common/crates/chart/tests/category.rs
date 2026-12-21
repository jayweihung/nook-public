//! 類別軸（`category_axis`）：12 個月的季節性長條，時間軸刻度、十字線都印類別名。資料在這裡造，預期值寫死。
use common_chart::category::category_axis;
use common_chart::chart::{Chart, ChartOptions, Histogram, HistogramOptions};
use common_chart::render::text::FixedWidthMeasurer;
use common_chart::render::Prim;

fn texts(p: &[Prim]) -> Vec<String> {
    p.iter()
        .filter_map(|p| match p {
            Prim::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn ticks_and_crosshair_show_category_names() {
    let labels: Vec<String> = (1..=12).map(|m| format!("{m}月")).collect();
    let (times, ticks, crosshair) = category_axis(labels.clone());
    let mut o = ChartOptions::default();
    o.time_scale.tick_mark_formatter = Some(ticks);
    o.time_formatter = Some(crosshair);
    // 預設每個刻度留 8 個字寬（一格 40px 只標得到每 3 個月）；設成最長的類別名「10月」3 個字
    o.time_scale.tick_mark_max_character_length = Some(3.0);
    let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 480.0, 240.0);
    c.set_times(times);
    c.set_histograms(vec![Histogram {
        values: (0..12).map(|i| Some(i as f64 - 5.0)).collect(),
        colors: Vec::new(),
        options: HistogramOptions::default(),
    }]);
    c.fit_content();
    let f = c.render();
    // 刻度照重要程度畫（月初那格先），照 x 排回左到右：12 個都標
    let mut axis: Vec<(f64, String)> = f
        .time_axis
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, x, .. } => Some((*x, text.clone())),
            _ => None,
        })
        .collect();
    axis.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(axis.into_iter().map(|a| a.1).collect::<Vec<_>>(), labels);
    // 十字線停在第 4 格（index 3）中間：時間標籤是「4月」
    let x = c.time_scale().index_to_coordinate(3);
    c.set_crosshair_position(x, 100.0);
    assert_eq!(texts(&c.render_cursor().time_axis_top), ["4月"]);
}

/// IV 微笑曲線：41 個價性 0.900…1.100。預設照假日期挑（第 31 格是假的 2 月 1 日，間距在那裡斷、第 0 格粗體）；
/// `uniform_tick_marks` 開了就從第一格起等距、都不粗體。
#[test]
fn uniform_tick_marks_are_evenly_spaced_and_not_bold() {
    let labels: Vec<String> = (0..41)
        .map(|i| format!("{:.3}", 0.9 + i as f64 * 0.005))
        .collect();
    let axis = |uniform: bool| -> Vec<(String, bool)> {
        let (times, ticks, _) = category_axis(labels.clone());
        let mut o = ChartOptions::default();
        o.time_scale.tick_mark_formatter = Some(ticks);
        o.time_scale.tick_mark_max_character_length = Some(5.0);
        o.time_scale.uniform_tick_marks = uniform;
        let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 1100.0, 240.0);
        c.set_times(times);
        c.set_histograms(vec![Histogram {
            values: (0..41).map(|i| Some(i as f64)).collect(),
            colors: Vec::new(),
            options: HistogramOptions::default(),
        }]);
        c.fit_content();
        let mut a: Vec<(f64, String, bool)> = c
            .render()
            .time_axis
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, x, font, .. } => Some((*x, text.clone(), font.contains("bold"))),
                _ => None,
            })
            .collect();
        a.sort_by(|a, b| a.0.total_cmp(&b.0));
        a.into_iter().map(|a| (a.1, a.2)).collect()
    };
    let got = axis(true);
    assert!(got.iter().all(|a| !a.1));
    let names: Vec<&str> = got.iter().map(|a| a.0.as_str()).collect();
    assert_eq!(
        names,
        [
            "0.900", "0.910", "0.920", "0.930", "0.940", "0.950", "0.960", "0.970", "0.980",
            "0.990", "1.000", "1.010", "1.020", "1.030", "1.040", "1.050", "1.060", "1.070",
            "1.080", "1.090", "1.100"
        ]
    );
    let old = axis(false);
    assert!(old[0].1, "預設第一格是粗體");
    assert!(old.iter().any(|a| a.0 == "1.055"), "預設在假月初斷開");
}
