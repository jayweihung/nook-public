//! 網站 `ticks/VolumeProfileOverlay.tsx`：量價分布（TradingView VRVP 樣式）。網站是 DOM 疊層，lightweight-charts 沒有，
//! 預期值照網站手算。右邊貼齊圖區右緣（價格軸左邊）、寬 = 圖區 18%（整張圖寬 < 768 時 12%）、最少 40；
//! 每個價位一條高 12 的長條，置中在那個價位；分時（Tick）買在左、賣在右，日線只有總量一條；
//! 寬照最大總量的比例，有量就至少 1px；整層 65% 不透明。
//! 靠左（網站 side='left'）：貼圖區左緣，分時是 [買][賣] 買貼左緣（網站 flex justify-start）。
//! POC／VAH／VAL、Naked POC 網站是 createPriceLine，這裡用 `Chart::set_price_lines`；VA 帶是 `Chart::set_value_area`。
//! shortcut: 透明度用每條長條自己的 alpha（網站是整層 opacity，長條互相重疊的地方會不一樣）；超出圖區的部分切掉

use super::Canvas;
use super::Scope;
use crate::helpers::color::parse_color;

pub const BAR_H: f64 = 12.0;
pub const OPACITY: f64 = 0.65;
/// 價值區外面的長條（`VpStyle::value_area` 有給時）
pub const OPACITY_OUTSIDE: f64 = 0.25;

/// 網站沒有的畫法，預設都關＝網站原樣（參考 NinjaTrader、Sierra Chart、TradingView 的量價分布設定）
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VpStyle {
    /// 長條區佔圖區寬的比例（夾在 0.05–0.5）；None＝網站的 18%／12%
    pub width_ratio: Option<f64>,
    /// 價值區的兩個價位（順序不拘）：價位在外面的長條畫淡，一眼看出 70% 的量在哪。None＝全部一樣
    pub value_area: Option<(f64, f64)>,
    /// 畫每個價位的外盤減內盤，不畫分價量：零線在長條區中間，正的往右（漲色）、負的往左（跌色），
    /// 差最大的那格占半個長條區。日 K 估算（`DailyApprox`）不分買賣，什麼都不畫
    pub delta: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VpLevel {
    pub price: f64,
    pub total_volume: f64,
    pub buy_volume: f64,
    pub sell_volume: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VpMode {
    /// 逐筆：買賣分開
    Tick,
    /// 日線估算：只有總量
    DailyApprox,
}

/// 量價分布要畫的資料（後端算好）；顏色用網站主題的 up／down／accent
#[derive(Clone, Debug)]
pub struct VolumeProfile {
    pub levels: Vec<VpLevel>,
    pub mode: VpMode,
    pub up_color: String,
    pub down_color: String,
    pub accent_color: String,
}

/// 零線（深淺底都看得到的灰）
const ZERO_LINE: &str = "rgba(128, 128, 128, 0.8)";

/// computeVpLayout：長條區的寬
pub fn histogram_width(chart_width: f64, pane_width: f64) -> f64 {
    let ratio = if chart_width < 768.0 { 0.12 } else { 0.18 };
    (pane_width * ratio).max(40.0)
}

/// 同 `histogram_width`，`ratio` 有給就用它（夾在 0.05–0.5），一樣最少 40
pub fn histogram_width_with(chart_width: f64, pane_width: f64, ratio: Option<f64>) -> f64 {
    match ratio {
        Some(r) => (pane_width * r.clamp(0.05, 0.5)).max(40.0),
        None => histogram_width(chart_width, pane_width),
    }
}

fn faded(color: &str, opacity: f64) -> String {
    let [r, g, b, a] = parse_color(color).unwrap_or([0.0, 0.0, 0.0, 1.0]);
    format!("rgba({r}, {g}, {b}, {})", a * opacity)
}

/// `ys[i]` 是 levels[i] 的 y（圖區 CSS 像素，None＝換不出來），畫在圖區座標（右緣 = pane_width）；`left` 貼左緣
#[allow(clippy::too_many_arguments)]
pub fn draw(
    ctx: &mut Canvas,
    scope: &Scope,
    vp: &VolumeProfile,
    ys: &[Option<f64>],
    chart_width: f64,
    pane_width: f64,
    pane_height: f64,
    left: bool,
) {
    draw_styled(
        ctx,
        scope,
        vp,
        ys,
        chart_width,
        pane_width,
        pane_height,
        left,
        VpStyle::default(),
    );
}

/// `draw` 加上 `VpStyle`
#[allow(clippy::too_many_arguments)]
pub fn draw_styled(
    ctx: &mut Canvas,
    scope: &Scope,
    vp: &VolumeProfile,
    ys: &[Option<f64>],
    chart_width: f64,
    pane_width: f64,
    pane_height: f64,
    left: bool,
    style: VpStyle,
) {
    let max_vol = vp
        .levels
        .iter()
        .map(|l| l.total_volume)
        .fold(f64::NEG_INFINITY, f64::max);
    if vp.levels.is_empty() || max_vol.is_nan() || max_vol <= 0.0 {
        return;
    }
    if style.delta && vp.mode == VpMode::DailyApprox {
        return;
    }
    let hw = histogram_width_with(chart_width, pane_width, style.width_ratio);
    let (hpr, vpr) = (scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
    // 買賣差的零線和最大的差；zero_span 是零線要畫的上下範圍
    let zero = if left {
        hw / 2.0
    } else {
        pane_width - hw / 2.0
    };
    let diff = |l: &VpLevel| l.buy_volume - l.sell_volume;
    let max_diff = vp.levels.iter().map(|l| diff(l).abs()).fold(0.0, f64::max);
    let mut zero_span: Option<(f64, f64)> = None;
    let width = |v: f64| {
        if v > 0.0 {
            (v / max_vol * hw).max(1.0)
        } else {
            0.0
        }
    };
    let colors = |opacity: f64| {
        (
            faded(&vp.up_color, opacity),
            faded(&vp.down_color, opacity),
            faded(&vp.accent_color, opacity),
        )
    };
    let (inside, outside) = (colors(OPACITY), colors(OPACITY_OUTSIDE));
    for (l, y) in vp.levels.iter().zip(ys) {
        let Some(y) = y.filter(|y| y.is_finite()) else {
            continue;
        };
        let top = (y - BAR_H / 2.0).max(0.0);
        let bottom = (y + BAR_H / 2.0).min(pane_height);
        if bottom <= top {
            continue;
        }
        let dim = style
            .value_area
            .is_some_and(|(a, b)| l.price < a.min(b) || l.price > a.max(b));
        let (up, down, accent) = if dim { &outside } else { &inside };
        if style.delta {
            if l.total_volume > 0.0 {
                let (a, b) = zero_span.unwrap_or((top, bottom));
                zero_span = Some((a.min(top), b.max(bottom)));
                let d = diff(l);
                if d != 0.0 {
                    let w = (d.abs() / max_diff * hw / 2.0).max(1.0);
                    let (x, color) = if d > 0.0 {
                        (zero, up)
                    } else {
                        (zero - w, down)
                    };
                    ctx.set_fill_style(color);
                    ctx.fill_rect(x * hpr, top * vpr, w * hpr, (bottom - top) * vpr);
                }
            }
            continue;
        }
        // 從貼齊的那一邊往裡排：分時是 [買][賣]，靠右時賣貼右緣、靠左時買貼左緣
        let mut parts: Vec<(f64, &String)> = match vp.mode {
            VpMode::Tick if l.total_volume > 0.0 => {
                vec![(width(l.sell_volume), down), (width(l.buy_volume), up)]
            }
            VpMode::Tick => Vec::new(),
            VpMode::DailyApprox => vec![(width(l.total_volume), accent)],
        };
        if left {
            parts.reverse();
        }
        let mut edge = if left { 0.0 } else { pane_width };
        for (w, color) in parts {
            let x = if left { edge } else { edge - w };
            if w > 0.0 {
                ctx.set_fill_style(color);
                ctx.fill_rect(x * hpr, top * vpr, w * hpr, (bottom - top) * vpr);
            }
            edge += if left { w } else { -w };
        }
    }
    if let Some((top, bottom)) = zero_span {
        ctx.set_fill_style(ZERO_LINE);
        ctx.fill_rect((zero - 0.5) * hpr, top * vpr, hpr, (bottom - top) * vpr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::Prim;

    fn rects(ctx: &Canvas) -> Vec<(f64, f64, f64, f64, String)> {
        ctx.prims
            .iter()
            .map(|p| match p {
                Prim::Rect { x, y, w, h, color } => (*x, *y, *w, *h, color.clone()),
                _ => panic!("{p:?}"),
            })
            .collect()
    }

    fn level(price: f64, buy: f64, sell: f64) -> VpLevel {
        VpLevel {
            price,
            total_volume: buy + sell,
            buy_volume: buy,
            sell_volume: sell,
        }
    }

    #[test]
    fn layout_width() {
        assert_eq!(histogram_width(1000.0, 900.0), 162.0);
        assert_eq!(histogram_width(640.0, 560.0), 67.2);
        assert_eq!(histogram_width(300.0, 240.0), 40.0);
    }

    #[test]
    fn tick_mode_buy_left_sell_right() {
        // 寬 1000、圖區 900 → 長條區 162；最大總量 100
        let vp = VolumeProfile {
            levels: vec![
                level(10.0, 60.0, 40.0),
                level(11.0, 0.1, 0.0),
                level(12.0, 0.0, 0.0),
                level(13.0, 5.0, 5.0),
            ],
            mode: VpMode::Tick,
            up_color: "#ef5350".into(),
            down_color: "#26a69a".into(),
            accent_color: "#2962ff".into(),
        };
        let scope = Scope {
            bitmap_width: 900.0,
            bitmap_height: 400.0,
            horizontal_pixel_ratio: 1.0,
            vertical_pixel_ratio: 1.0,
        };
        let mut ctx = Canvas::default();
        draw(
            &mut ctx,
            &scope,
            &vp,
            &[Some(100.0), Some(200.0), Some(250.0), Some(397.0)],
            1000.0,
            900.0,
            400.0,
            false,
        );
        let up = "rgba(239, 83, 80, 0.65)".to_string();
        let down = "rgba(38, 166, 154, 0.65)".to_string();
        let want = [
            // 賣 40% = 64.8 貼右緣，買 60% = 97.2 在左邊
            (835.2, 94.0, 64.8, 12.0, &down),
            (738.0, 94.0, 97.2, 12.0, &up),
            // 很小的量至少 1px；沒有量的不畫
            (899.0, 194.0, 1.0, 12.0, &up),
            // 超出圖區下緣的切掉：391..400
            (891.9, 391.0, 8.1, 9.0, &down),
            (883.8, 391.0, 8.1, 9.0, &up),
        ];
        let got = rects(&ctx);
        assert_eq!(got.len(), want.len(), "{got:?}");
        for (g, w) in got.iter().zip(want) {
            let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
            assert!(
                close(g.0, w.0)
                    && close(g.1, w.1)
                    && close(g.2, w.2)
                    && close(g.3, w.3)
                    && &g.4 == w.4,
                "{g:?} vs {w:?}"
            );
        }
    }

    #[test]
    fn left_side_buy_at_left_edge() {
        // 同上一個的第一列：買 97.2 貼左緣，賣 64.8 接在它右邊；日線那種一條也貼左緣
        let mut vp = VolumeProfile {
            levels: vec![level(10.0, 60.0, 40.0)],
            mode: VpMode::Tick,
            up_color: "#ef5350".into(),
            down_color: "#26a69a".into(),
            accent_color: "#2962ff".into(),
        };
        let scope = Scope {
            bitmap_width: 900.0,
            bitmap_height: 400.0,
            horizontal_pixel_ratio: 1.0,
            vertical_pixel_ratio: 1.0,
        };
        let run = |vp: &VolumeProfile| {
            let mut ctx = Canvas::default();
            draw(
                &mut ctx,
                &scope,
                vp,
                &[Some(100.0)],
                1000.0,
                900.0,
                400.0,
                true,
            );
            rects(&ctx)
        };
        let got = run(&vp);
        let up = "rgba(239, 83, 80, 0.65)".to_string();
        let down = "rgba(38, 166, 154, 0.65)".to_string();
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].0, got[0].4.clone()), (0.0, up));
        assert!((got[0].2 - 97.2).abs() < 1e-9);
        assert!((got[1].0 - 97.2).abs() < 1e-9 && got[1].4 == down);
        vp.mode = VpMode::DailyApprox;
        let got = run(&vp);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, 0.0);
        assert!((got[0].2 - 162.0).abs() < 1e-9);
    }

    #[test]
    fn style_width_and_dim_outside_value_area() {
        assert_eq!(histogram_width_with(1000.0, 900.0, None), 162.0);
        assert_eq!(histogram_width_with(1000.0, 900.0, Some(0.3)), 270.0);
        // 夾在 0.05–0.5，一樣最少 40
        assert_eq!(histogram_width_with(1000.0, 900.0, Some(0.9)), 450.0);
        assert_eq!(histogram_width_with(1000.0, 900.0, Some(0.01)), 45.0);
        assert_eq!(histogram_width_with(1000.0, 300.0, Some(0.1)), 40.0);
        let vp = VolumeProfile {
            levels: vec![
                level(9.0, 50.0, 0.0),
                level(10.0, 100.0, 0.0),
                level(12.0, 50.0, 0.0),
                level(12.5, 0.0, 50.0),
            ],
            mode: VpMode::Tick,
            up_color: "#ef5350".into(),
            down_color: "#26a69a".into(),
            accent_color: "#2962ff".into(),
        };
        let scope = Scope {
            bitmap_width: 900.0,
            bitmap_height: 400.0,
            horizontal_pixel_ratio: 1.0,
            vertical_pixel_ratio: 1.0,
        };
        let mut ctx = Canvas::default();
        draw_styled(
            &mut ctx,
            &scope,
            &vp,
            &[Some(300.0), Some(200.0), Some(100.0), Some(50.0)],
            1000.0,
            900.0,
            400.0,
            false,
            VpStyle {
                width_ratio: Some(0.3),
                // 順序反過來給也一樣；剛好在邊上的 10、12 算裡面
                value_area: Some((12.0, 10.0)),
                delta: false,
            },
        );
        let got: Vec<(f64, f64, String)> =
            rects(&ctx).into_iter().map(|r| (r.0, r.2, r.4)).collect();
        assert_eq!(
            got,
            [
                (765.0, 135.0, "rgba(239, 83, 80, 0.25)".to_string()),
                (630.0, 270.0, "rgba(239, 83, 80, 0.65)".to_string()),
                (765.0, 135.0, "rgba(239, 83, 80, 0.65)".to_string()),
                (765.0, 135.0, "rgba(38, 166, 154, 0.25)".to_string()),
            ]
        );
        // 日線那種一條也一樣淡
        let mut daily = vp.clone();
        daily.mode = VpMode::DailyApprox;
        let mut ctx = Canvas::default();
        draw_styled(
            &mut ctx,
            &scope,
            &daily,
            &[Some(300.0), Some(200.0)],
            1000.0,
            900.0,
            400.0,
            false,
            VpStyle {
                width_ratio: None,
                value_area: Some((10.0, 12.0)),
                delta: false,
            },
        );
        let got: Vec<String> = rects(&ctx).into_iter().map(|r| r.4).collect();
        assert_eq!(got, ["rgba(41, 98, 255, 0.25)", "rgba(41, 98, 255, 0.65)"]);
        // 分時：總量是 0 的價位不畫，就算買賣量有數字（資料不一致時照總量）
        let mut odd = vp.clone();
        odd.levels[0] = VpLevel {
            price: 9.0,
            total_volume: 0.0,
            buy_volume: 5.0,
            sell_volume: 0.0,
        };
        let mut ctx = Canvas::default();
        draw(
            &mut ctx,
            &scope,
            &odd,
            &[Some(300.0)],
            1000.0,
            900.0,
            400.0,
            false,
        );
        assert!(rects(&ctx).is_empty());
    }

    /// 寬 1000、圖區 900 → 長條區 162：零線靠右在 819、靠左在 81，最大的差（40）占 81
    #[test]
    fn delta_is_buy_minus_sell_around_a_zero_line() {
        let mut vp = VolumeProfile {
            levels: vec![
                level(10.0, 60.0, 20.0),
                level(11.0, 10.0, 30.0),
                level(12.0, 5.0, 5.0),
                level(13.0, 0.0, 0.0),
            ],
            mode: VpMode::Tick,
            up_color: "#ef5350".into(),
            down_color: "#26a69a".into(),
            accent_color: "#2962ff".into(),
        };
        let scope = Scope {
            bitmap_width: 900.0,
            bitmap_height: 400.0,
            horizontal_pixel_ratio: 1.0,
            vertical_pixel_ratio: 1.0,
        };
        let ys = [Some(300.0), Some(200.0), Some(100.0), Some(50.0)];
        let run = |vp: &VolumeProfile, left: bool| {
            let mut ctx = Canvas::default();
            let style = VpStyle {
                delta: true,
                ..VpStyle::default()
            };
            draw_styled(&mut ctx, &scope, vp, &ys, 1000.0, 900.0, 400.0, left, style);
            rects(&ctx)
        };
        let up = "rgba(239, 83, 80, 0.65)".to_string();
        let down = "rgba(38, 166, 154, 0.65)".to_string();
        // 差 0 的價位沒有長條、但零線蓋得到；沒量的價位都不算
        let want = |zero: f64| {
            vec![
                (zero, 294.0, 81.0, 12.0, up.clone()),
                (zero - 40.5, 194.0, 40.5, 12.0, down.clone()),
                (zero - 0.5, 94.0, 1.0, 212.0, ZERO_LINE.to_string()),
            ]
        };
        assert_eq!(run(&vp, false), want(819.0));
        assert_eq!(run(&vp, true), want(81.0));
        vp.mode = VpMode::DailyApprox;
        assert!(run(&vp, false).is_empty());
    }

    #[test]
    fn daily_mode_single_bar_hidpi() {
        let vp = VolumeProfile {
            levels: vec![level(10.0, 30.0, 20.0), level(11.0, 10.0, 15.0)],
            mode: VpMode::DailyApprox,
            up_color: "#ef5350".into(),
            down_color: "#26a69a".into(),
            accent_color: "#2962ff".into(),
        };
        let scope = Scope {
            bitmap_width: 1120.0,
            bitmap_height: 800.0,
            horizontal_pixel_ratio: 2.0,
            vertical_pixel_ratio: 2.0,
        };
        let mut ctx = Canvas::default();
        // 寬 640 < 768 → 12%：560 × 0.12 = 67.2；第二條 25/50 = 33.6
        draw(
            &mut ctx,
            &scope,
            &vp,
            &[Some(100.0), None],
            640.0,
            560.0,
            400.0,
            false,
        );
        let r = rects(&ctx);
        assert_eq!(r.len(), 1);
        let (x, y, w, h, c) = &r[0];
        assert!(
            (x - (560.0 - 67.2) * 2.0).abs() < 1e-9
                && *y == 188.0
                && (w - 134.4).abs() < 1e-9
                && *h == 24.0,
            "{r:?}"
        );
        assert_eq!(c, "rgba(41, 98, 255, 0.65)");
        // 沒有 y 的那條跳過；換一組有 y 的
        let mut ctx = Canvas::default();
        draw(
            &mut ctx,
            &scope,
            &vp,
            &[None, Some(50.0)],
            640.0,
            560.0,
            400.0,
            false,
        );
        let r = rects(&ctx);
        assert!(r.len() == 1 && (r[0].2 - 67.2).abs() < 1e-9, "{r:?}");
    }
}
