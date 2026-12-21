//! 對照 lightweight-charts v5.3.0 tests/unittests/formatters.spec.ts（預期值照抄）。
use common_chart::formatters::{PercentageFormatter, PriceFormatter, VolumeFormatter};

#[test]
fn percent_formatter() {
    assert_eq!(PercentageFormatter::new(100).format(1.5), "1.50%");
}

#[test]
fn price_formatter() {
    assert_eq!(PriceFormatter::new(100, 1.0).format(1.5), "1.50");
    assert_eq!(PriceFormatter::new(1000, 1.0).format(1.5), "1.500");
    assert_eq!(PriceFormatter::new(1000, 250.0).format(1.6), "1.500");
    assert_eq!(PriceFormatter::new(100, 1.0).format(-1.5), "\u{2212}1.50");
}

#[test]
fn price_formatter_rounds_to_min_move_when_min_move_ge_1() {
    let f = PriceFormatter::new(1, 1.0);
    assert_eq!(f.format(12.4), "12");
    assert_eq!(f.format(12.6), "13");
    assert_eq!(f.format(99.9), "100");
    assert_eq!(f.format(-12.6), "\u{2212}13");
    let f = PriceFormatter::new(1, 5.0);
    assert_eq!(f.format(12.4), "10");
    assert_eq!(f.format(12.6), "15");
    assert_eq!(f.format(14.9), "15");
    let f = PriceFormatter::new(10, 20.0);
    assert_eq!(f.format(12.9), "12.0");
    assert_eq!(f.format(13.1), "14.0");
}

#[test]
fn volume_formatter() {
    let f = VolumeFormatter::new(3);
    assert_eq!(f.format(1.0), "1");
    assert_eq!(f.format(10.0), "10");
    assert_eq!(f.format(100.0), "100");
    assert_eq!(f.format(1000.0), "1K");
    assert_eq!(f.format(5500.0), "5.5K");
    assert_eq!(f.format(1155000.0), "1.155M");
}
