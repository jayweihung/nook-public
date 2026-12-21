//! 成交量柱：量是 0 的那根不畫（指數、期貨後端給 0，以前整排縮成一條紅綠虛線，#143）；
//! 量全是 0 時下緣留給量的那段也收回來
use common_chart::chart::{Bar, Chart, ChartOptions, Theme};
use common_chart::model::horz_scale_time::HorzTime;
use common_chart::render::text::FixedWidthMeasurer;
use common_chart::render::Prim;

fn pane(volume_on: bool, volumes: &[f64]) -> Vec<Prim> {
    let mut o = ChartOptions::quarktech(Theme::Dark);
    if !volume_on {
        o.volume = None;
        let ps = &mut o.right_price_scale;
        ps.scale_margins_bottom = ps.scale_margins_top;
    }
    let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
    let day = |i: usize| HorzTime::parse_business_day(&format!("2026-01-{:02}", i + 1)).unwrap();
    c.set_data(
        (volumes.iter().enumerate())
            .map(|(i, &v)| Bar {
                time: day(i),
                open: 100.0,
                high: 102.0,
                low: 98.0,
                close: 100.0 + i as f64,
                volume: v,
            })
            .collect(),
    );
    c.fit_content();
    c.render().pane
}

#[test]
fn zero_volume_bars_are_not_drawn() {
    // 量全是 0：畫出來跟沒開成交量、下緣同上緣一模一樣
    assert_eq!(pane(true, &[0.0; 6]), pane(false, &[0.0; 6]));
    // 有量的照畫
    assert_ne!(
        pane(true, &[0.0, 0.0, 500.0, 0.0, 0.0, 0.0]),
        pane(false, &[0.0, 0.0, 500.0, 0.0, 0.0, 0.0])
    );
}
