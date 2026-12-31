//! 多張圖共用同一條日期軸：同一段範圍，同一天在每一張同一個 x。
use common_chart::chart::{Chart, ChartOptions, Line, LineOptions};
use common_chart::model::horz_scale_time::HorzTime;
use common_chart::render::text::FixedWidthMeasurer;

const N: usize = 60;

/// 60 天的日期軸，線只有前 `have` 天有值
fn chart(have: usize, base_at_last: bool) -> Chart {
    let mut o = ChartOptions::default();
    o.time_scale.fix_left_edge = true;
    o.time_scale.fix_right_edge = true;
    let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
    c.set_base_at_last_time(base_at_last);
    c.set_times(
        (0..N)
            .map(|i| HorzTime::Timestamp(1_700_000_000 + i as i64 * 86400))
            .collect(),
    );
    c.set_lines(vec![Line {
        values: (0..N).map(|i| (i < have).then_some(i as f64)).collect(),
        options: LineOptions::moving_average("#2962ff"),
    }]);
    c.set_visible_logical_range(30.0, 59.0);
    c.render();
    c
}

fn range(c: &Chart) -> (f64, f64) {
    c.time_scale().visible_logical_range().unwrap()
}

#[test]
fn late_data_shows_the_same_days_as_the_others() {
    let full = chart(N, true);
    let late = chart(N - 5, true);
    assert_eq!(range(&late), range(&full));
    assert_eq!(range(&late).1.round(), (N - 1) as f64);
}

/// 沒開的照舊：貼齊自己最後一個有值的點
#[test]
fn off_by_default_the_right_edge_is_the_last_value() {
    assert_eq!(range(&chart(N - 5, false)).1.round(), (N - 6) as f64);
}
