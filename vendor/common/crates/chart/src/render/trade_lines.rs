//! 圖上的交易線（部位、委託、停損停利、還沒送出的預覽單）。lightweight-charts 沒有這個；樣子參考 TradingView
//! Trading Platform 的 order line／position line（IOrderLineAdapter：一條橫線＋數量框＋文字框＋取消鈕，可拖）
//! 和它的圖上交易（預覽單先顯示「確認／放棄」，確認後才送）。這裡只管畫和命中，送不送單、要不要確認由 App 決定。
//!
//! 一條線＝整個圖區寬的橫線＋貼右邊的一組框：〔↕（可拖的才有）〕〔數量〕〔文字〕〔按鈕…〕。框高 20、字 11px 等寬、左右留白 6、框距 2、
//! 離圖區右緣 8。數量框是實心（字自動挑黑白），文字框和按鈕是 `surface` 底＋1px 色框（蓋住後面的 K 棒）。
//! 幾條線的價格很近、框會疊在一起時，後面那條的框往左排（線還是在自己的價位），所以每一條都看得到、點得到。
//! 價位跑出畫面時不畫線，框貼在上緣或下緣、文字前面加 ▲ 或 ▼：掛著的單不會因為捲動就看不到；
//! 同一邊超過 3 條就收成一顆「▲ 還有 N 張」（裡面有要注意的單就變實心加「!」）。按鈕離前面的框 10px（其他框距 2），免得誤點。
//! 價格軸上的標籤用 `AxisPill`（`PillValue::Fixed`）配，那邊本來就會跟其他膠囊互相讓開。
//! 座標是圖區的 CSS 像素。

use super::axis_pills::{text_color, MONO_FONT};
use super::text::{make_font, measure_text, TextMeasurer};
use super::{dash_pattern, Canvas, LineStyle, Scope, TextAlign, TextBaseline};
use crate::chart::Source;

pub const BOX_H: f64 = 20.0;
const FONT: f64 = 11.0;
const PAD_X: f64 = 6.0;
const BOX_GAP: f64 = 2.0;
const RIGHT_INSET: f64 = 8.0;
/// 疊到時往左排，兩組框之間留多少
const STACK_GAP: f64 = 6.0;
/// 按鈕（✕）離前面的框多遠：比框距大，免得拖把手、點文字時誤點到
const ACTION_GAP: f64 = 10.0;
/// 同一邊（上緣或下緣）跑出畫面的線超過幾條就收成一顆「還有 N 張」
const MAX_PINNED: usize = 3;
const RADIUS: f64 = 4.0;
/// 點不到框時，離線多近算點到線（PriceLineOptions.hitTestTolerance 預設 7）
pub const LINE_TOLERANCE: f64 = 7.0;

#[derive(Clone, Debug, PartialEq)]
pub struct TradeLine {
    pub price: f64,
    /// 線、框、字的顏色
    pub color: String,
    /// 虛線（委託、停損停利、預覽單）；部位用實線
    pub dashed: bool,
    /// 文字框（「限價買 612」「+1,250（+2.1%）」）
    pub text: String,
    /// 數量框（「2 張」）；空字串不畫
    pub quantity: String,
    /// 文字框後面的按鈕（「✕」「確認」「放棄」「＋停損」）；`trade_line_at` 回第幾顆
    pub actions: Vec<String>,
    /// 可以拖的線（草稿單、可改價的委託）：那組框最前面多一顆「↕」，一看就知道能拖；點它算點到線
    pub handle: bool,
    /// 要人注意的單（送出後沒回音、待對帳、被拒）：文字框也變實心、字前面加「! 」。顏色由呼叫端給警示色
    pub alert: bool,
    /// 價格照哪個數列的價格軸換 y
    pub series: Source,
}

/// 一條交易線額外的樣子（`Chart::set_trade_line_styles`，照索引對 `set_trade_lines` 的線）。預設＝原本的樣子。
/// 條件線設計（12/4）要的：委託實線、條件虛線、提醒點線；框裡一顆自己顏色的小牌（紫色「紙上」、藍底「策略」）
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TradeLineStyle {
    /// 橫線的線型；None＝照 `TradeLine::dashed`。`Dashed` 是交易線原本的虛線（4、3），其他照 `dash_pattern`（線寬 1）
    pub line_style: Option<LineStyle>,
    /// 數量框改成空心（底色＋色框，跟文字框一樣）；預設實心
    pub hollow_quantity: bool,
    /// 文字框後面的小牌：（字, 底色），實心、字自動挑黑白；點它算點到文字框
    pub badge: Option<(String, String)>,
    /// 同一組的線（一次拉一組、每條各觸發一次）：編號一樣的線，框的左邊用一條直線串起來；「1/3」由呼叫端放在字或小牌
    pub group: Option<u32>,
    /// 可拖的線（`TradeLine::handle`）的把手改成實心圓點、半徑這麼大（手機：48dp 換成 CSS 像素的一半）；None＝「↕」框。
    /// 圓點比框高時不會把別條線擠開，所以只給選中的那一條
    pub handle_radius: Option<f64>,
}

/// 游標在交易線的哪個部分
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TradeLinePart {
    /// 橫線（拖它改價）
    Line,
    Quantity,
    Text,
    Action(usize),
    /// 「▲ 還有 N 張」那顆（同一邊跑出畫面的線太多時收成一顆）；索引是其中離畫面最近的那條
    More,
}

/// 排好位置的一條線
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    /// `set_trade_lines` 的索引
    pub index: usize,
    /// 橫線的 y；跑出畫面是 None（不畫線）
    pub line_y: Option<f64>,
    /// 那組框的中心 y（夾在圖區裡）
    pub box_y: f64,
    pub boxes: Vec<PlacedBox>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlacedBox {
    pub part: TradeLinePart,
    /// 左緣
    pub x: f64,
    pub w: f64,
    pub text: String,
    /// 實心（數量框、要注意的單的文字框）；不然是 `surface` 底＋色框
    pub solid: bool,
    /// 這顆自己的顏色（小牌）；None＝線的顏色
    pub color: Option<String>,
    /// 圓點把手的半徑（`w` 是直徑）；None＝一般的框
    pub radius: Option<f64>,
}

impl Placed {
    fn left(&self) -> f64 {
        self.boxes.first().map_or(0.0, |b| b.x)
    }
    fn right(&self) -> f64 {
        self.boxes.last().map_or(0.0, |b| b.x + b.w)
    }
    /// 這組框佔的地方 [左, 上, 右, 下]：移進圖裡的價格膠囊讓開它（不然蓋到 ✕、狀態字）
    pub fn rect(&self) -> [f64; 4] {
        let h = BOX_H / 2.0;
        [self.left(), self.box_y - h, self.right(), self.box_y + h]
    }
}

/// 拖線改價時把價格對到跳動單位、夾在漲跌停之間：先四捨五入到 `tick` 的整數倍，超出 `min`／`max`（跌停／漲停）就取界線內
/// 最靠近界線的那一檔（界線本身不在檔位上時往裡面取）。`tick` 由呼叫端照那個價位給；`tick <= 0` 不對齊只夾
pub fn snap_price(price: f64, tick: f64, min: Option<f64>, max: Option<f64>) -> f64 {
    // 0.05 × 2011 這種乘出來會帶浮點尾巴，收到小數 6 位
    let clean = |v: f64| (v * 1e6).round() / 1e6;
    if tick <= 0.0 {
        return price.clamp(min.unwrap_or(f64::MIN), max.unwrap_or(f64::MAX));
    }
    let mut n = (price / tick).round();
    if let Some(max) = max {
        n = n.min((max / tick + 1e-9).floor());
    }
    if let Some(min) = min {
        n = n.max((min / tick - 1e-9).ceil());
    }
    clean(n * tick)
}

/// `ys` 是每條線的價格換成的 y（換不出來的不畫）。`avoid` 是圖上已經佔住的框（左、右、上、下）：
/// 時間點直線上面那顆字、App 自己畫在圖區的膠囊和資訊列；交易線的框疊到它就往左排
pub fn layout(
    lines: &[TradeLine],
    ys: &[Option<f64>],
    avoid: &[(f64, f64, f64, f64)],
    pane_w: f64,
    pane_h: f64,
    m: &dyn TextMeasurer,
) -> Vec<Placed> {
    layout_styled(lines, &[], ys, avoid, pane_w, pane_h, m)
}

/// `layout` 加上每條線的 `TradeLineStyle`（比線少的當預設）
pub fn layout_styled(
    lines: &[TradeLine],
    styles: &[TradeLineStyle],
    ys: &[Option<f64>],
    avoid: &[(f64, f64, f64, f64)],
    pane_w: f64,
    pane_h: f64,
    m: &dyn TextMeasurer,
) -> Vec<Placed> {
    let font = make_font(FONT, MONO_FONT, None);
    let width = |t: &str| (measure_text(m, t, &font) + 2.0 * PAD_X).max(BOX_H);
    let top_y = BOX_H / 2.0;
    let bottom_y = (pane_h - BOX_H / 2.0).max(top_y);
    // 同一邊跑出畫面的線太多：收成一顆，掛在離畫面最近的那條上
    let off_side = |y: f64| (y < 0.0).then_some(true).or((y > pane_h).then_some(false));
    let mut collapsed: Vec<(usize, PlacedBox, f64)> = Vec::new();
    for up in [true, false] {
        let mut off: Vec<(usize, f64)> = (ys.iter().enumerate())
            .filter_map(|(i, y)| Some((i, (*y)?)))
            .filter(|(i, y)| *i < lines.len() && off_side(*y) == Some(up))
            .collect();
        if off.len() <= MAX_PINNED {
            continue;
        }
        off.sort_by(|a, b| {
            if up {
                b.1.total_cmp(&a.1)
            } else {
                a.1.total_cmp(&b.1)
            }
        });
        let alert = off.iter().any(|(i, _)| lines[*i].alert);
        let text = format!(
            "{}{}還有 {} 張",
            if up { "▲ " } else { "▼ " },
            if alert { "! " } else { "" },
            off.len()
        );
        let w = width(&text);
        let b = PlacedBox {
            part: TradeLinePart::More,
            x: 0.0,
            w,
            text,
            solid: alert,
            color: None,
            radius: None,
        };
        collapsed.push((off[0].0, b, if up { top_y } else { bottom_y }));
    }
    let is_collapsed =
        |y: f64| off_side(y).is_some_and(|up| collapsed.iter().any(|c| (c.2 == top_y) == up));
    let mut out: Vec<Placed> = Vec::new();
    let groups = (lines.iter().zip(ys).enumerate())
        .filter_map(|(index, (l, y))| Some((index, l, (*y)?)))
        .filter(|(_, _, y)| !is_collapsed(*y))
        .map(|(index, l, y)| {
            let off = match off_side(y) {
                Some(true) => "▲ ",
                Some(false) => "▼ ",
                None => "",
            };
            let mark = if l.alert { "! " } else { "" };
            let mut boxes = Vec::new();
            let style = styles.get(index);
            let mut push = |part, text: String, solid, color: Option<String>| {
                let w = width(&text);
                boxes.push(PlacedBox {
                    part,
                    x: 0.0,
                    w,
                    text,
                    solid,
                    color,
                    radius: None,
                })
            };
            if l.handle {
                push(TradeLinePart::Line, "↕".into(), false, None);
            }
            if !l.quantity.is_empty() {
                let hollow = style.is_some_and(|s| s.hollow_quantity);
                push(TradeLinePart::Quantity, l.quantity.clone(), !hollow, None);
            }
            push(
                TradeLinePart::Text,
                format!("{off}{mark}{}", l.text),
                l.alert,
                None,
            );
            if let Some((text, color)) = style.and_then(|s| s.badge.clone()) {
                push(TradeLinePart::Text, text, true, Some(color));
            }
            for (i, a) in l.actions.iter().enumerate() {
                push(TradeLinePart::Action(i), a.clone(), false, None);
            }
            if let (true, Some(r)) = (l.handle, style.and_then(|s| s.handle_radius)) {
                boxes[0] = PlacedBox {
                    part: TradeLinePart::Line,
                    x: 0.0,
                    w: 2.0 * r,
                    text: String::new(),
                    solid: true,
                    color: None,
                    radius: Some(r),
                };
            }
            (
                index,
                off.is_empty().then_some(y),
                y.clamp(top_y, bottom_y),
                boxes,
            )
        })
        .chain((collapsed.iter()).map(|(index, b, y)| (*index, None, *y, vec![b.clone()])));
    for (index, line_y, mut box_y, mut boxes) in groups {
        let gap = |b: &PlacedBox| match b.part {
            TradeLinePart::Action(0) => ACTION_GAP,
            _ => BOX_GAP,
        };
        let total =
            boxes.iter().map(|b| b.w).sum::<f64>() + boxes.iter().skip(1).map(gap).sum::<f64>();
        // 跟前面排好的疊到（上下差不到一個框高）就排到它左邊；排過去可能又疊到另一組，所以重看到不動為止
        let mut right = pane_w - RIGHT_INSET;
        // 窄畫面（手機直向）往左排到出了左緣：換一列（往畫面中間挪一個框高）從右邊重排，不讓字被切掉
        let mut rows = 0;
        loop {
            let left = right - total;
            if left < 0.0 && right < pane_w - RIGHT_INSET && rows < 8 {
                rows += 1;
                let toward = if box_y > pane_h / 2.0 { -1.0 } else { 1.0 };
                box_y = (box_y + toward * (BOX_H + BOX_GAP)).clamp(top_y, bottom_y);
                right = pane_w - RIGHT_INSET;
                continue;
            }
            let (top, bottom) = (box_y - BOX_H / 2.0, box_y + BOX_H / 2.0);
            let pushed = (out.iter())
                .map(|p| {
                    (
                        p.left(),
                        p.right(),
                        p.box_y - BOX_H / 2.0,
                        p.box_y + BOX_H / 2.0,
                    )
                })
                .chain(avoid.iter().copied())
                .filter(|p| p.2 < bottom + BOX_GAP && top - BOX_GAP < p.3)
                .filter(|p| left < p.1 && p.0 < right)
                .map(|p| p.0 - STACK_GAP)
                .fold(right, f64::min);
            if pushed == right {
                break;
            }
            right = pushed;
        }
        let mut x = right - total;
        for (i, b) in boxes.iter_mut().enumerate() {
            if i > 0 {
                x += gap(b);
            }
            b.x = x;
            x += b.w;
        }
        out.push(Placed {
            index,
            line_y,
            box_y,
            boxes,
        });
    }
    out
}

/// 游標下的交易線：先看框（排版後框不會互相蓋到），再看線（離 `LINE_TOLERANCE` 內最近的）
pub fn hit(placed: &[Placed], x: f64, y: f64) -> Option<(usize, TradeLinePart)> {
    hit_within(placed, x, y, LINE_TOLERANCE)
}

/// `hit`，離線多近算點到線由呼叫端給（手指比滑鼠粗）
pub fn hit_within(
    placed: &[Placed],
    x: f64,
    y: f64,
    tolerance: f64,
) -> Option<(usize, TradeLinePart)> {
    let on_box = placed.iter().find_map(|p| {
        let inside = |b: &&PlacedBox| match b.radius {
            Some(r) => (x - b.x - r).powi(2) + (y - p.box_y).powi(2) <= r * r,
            None => (y - p.box_y).abs() <= BOX_H / 2.0 && x >= b.x && x < b.x + b.w,
        };
        p.boxes.iter().find(inside).map(|b| (p.index, b.part))
    });
    on_box.or_else(|| {
        placed
            .iter()
            .filter_map(|p| Some((p.index, (p.line_y? - y).abs())))
            .filter(|(_, d)| *d <= tolerance)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| (i, TradeLinePart::Line))
    })
}

pub fn draw(
    ctx: &mut Canvas,
    scope: &Scope,
    lines: &[TradeLine],
    placed: &[Placed],
    pane_w: f64,
    surface: &str,
) {
    draw_styled(ctx, scope, lines, &[], placed, pane_w, surface);
}

/// `draw` 加上每條線的 `TradeLineStyle`（線型；小牌的顏色已經在 `placed` 裡）
pub fn draw_styled(
    ctx: &mut Canvas,
    scope: &Scope,
    lines: &[TradeLine],
    styles: &[TradeLineStyle],
    placed: &[Placed],
    pane_w: f64,
    surface: &str,
) {
    ctx.save();
    ctx.scale(scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
    ctx.set_text_align(TextAlign::Center);
    ctx.set_text_baseline(TextBaseline::Middle);
    ctx.set_font(&make_font(FONT, MONO_FONT, None));
    ctx.set_line_width(1.0);
    // 線全部先畫，框蓋在所有線上面
    for p in placed {
        let (l, Some(y)) = (&lines[p.index], p.line_y) else {
            continue;
        };
        ctx.set_stroke_style(&l.color);
        let style = styles.get(p.index).and_then(|s| s.line_style);
        ctx.set_line_dash(match style {
            None if !l.dashed => vec![],
            None | Some(LineStyle::Dashed) => vec![4.0, 3.0],
            Some(other) => dash_pattern(other, 1.0),
        });
        ctx.begin_path();
        ctx.move_to(0.0, y.floor() + 0.5);
        ctx.line_to(pane_w, y.floor() + 0.5);
        ctx.stroke();
    }
    ctx.set_line_dash(vec![]);
    // 同一組的線：框左邊一條直線串起來（顏色照組裡第一條）
    let group = |p: &Placed| styles.get(p.index).and_then(|s| s.group);
    for (i, first) in placed.iter().enumerate() {
        let Some(g) = group(first).filter(|g| !placed[..i].iter().any(|p| group(p) == Some(*g)))
        else {
            continue;
        };
        let members = || placed.iter().filter(|p| group(p) == Some(g));
        let (top, bottom) = members().fold((f64::MAX, f64::MIN), |(a, b), p| {
            (a.min(p.box_y), b.max(p.box_y))
        });
        if bottom <= top {
            continue;
        }
        let x = (members().map(Placed::left).fold(f64::MAX, f64::min) - STACK_GAP).floor() + 0.5;
        ctx.set_stroke_style(&lines[first.index].color);
        ctx.begin_path();
        ctx.move_to(x, top);
        ctx.line_to(x, bottom);
        ctx.stroke();
    }
    for p in placed {
        let l = &lines[p.index];
        let top = p.box_y - BOX_H / 2.0;
        for b in &p.boxes {
            let color = b.color.as_deref().unwrap_or(&l.color);
            ctx.begin_path();
            if let Some(r) = b.radius {
                ctx.arc(b.x + r, p.box_y, r, 0.0, std::f64::consts::TAU, false);
                ctx.set_fill_style(color);
                ctx.fill();
                continue;
            }
            if b.solid {
                ctx.round_rect(b.x, top, b.w, BOX_H, [RADIUS; 4]);
                ctx.set_fill_style(color);
                ctx.fill();
                ctx.set_fill_style(text_color(color));
            } else {
                ctx.round_rect(b.x + 0.5, top + 0.5, b.w - 1.0, BOX_H - 1.0, [RADIUS; 4]);
                ctx.set_fill_style(surface);
                ctx.fill();
                ctx.set_stroke_style(color);
                ctx.stroke();
                ctx.set_fill_style(color);
            }
            ctx.fill_text(&b.text, b.x + b.w / 2.0, p.box_y);
        }
    }
    ctx.restore();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::text::FixedWidthMeasurer;

    fn plain(text: &str) -> TradeLine {
        TradeLine {
            price: 0.0,
            color: "#000".into(),
            dashed: true,
            text: text.into(),
            quantity: String::new(),
            actions: vec![],
            alert: false,
            handle: false,
            series: Source::Candles,
        }
    }

    /// 窄畫面兩條同價的單：第二組往左排會出左緣，改換一列（往畫面中間挪 22）從右邊重排，字不被切掉（手機直向 12/14 截圖）
    #[test]
    fn narrow_pane_wraps_to_next_row() {
        let m = &FixedWidthMeasurer;
        let long = || plain("XXXXXXXXXX"); // 10 字 × 6.6 ＋ 左右 12 = 78
        let p = layout(
            &[long(), long()],
            &[Some(100.0), Some(100.0)],
            &[],
            120.0,
            400.0,
            m,
        );
        assert_eq!((p[0].box_y, p[0].rect()[0]), (100.0, 34.0));
        // 在上半：往下一列；在下半：往上一列
        assert_eq!((p[1].box_y, p[1].rect()[0]), (122.0, 34.0));
        let p = layout(
            &[long(), long()],
            &[Some(300.0), Some(300.0)],
            &[],
            120.0,
            400.0,
            m,
        );
        assert_eq!(p[1].box_y, 278.0);
    }

    /// 排開的邊界：兩組框上下差 22（框高 20＋框距 2）剛好不算疊到；讓開的框剛好貼邊也不算
    #[test]
    fn layout_overlap_edges() {
        let m = &FixedWidthMeasurer;
        // 「X」寬 20，右緣離 200 留 8：框在 172..192，上下 y±10
        let right_of = |p: &Placed| p.boxes.last().map(|b| b.x + b.w).unwrap();
        let two = |dy: f64| {
            let p = layout(
                &[plain("X"), plain("X")],
                &[Some(100.0), Some(100.0 + dy)],
                &[],
                200.0,
                400.0,
                m,
            );
            right_of(&p[1])
        };
        assert_eq!(two(22.0), 192.0);
        assert_eq!(two(21.9), 166.0);
        assert_eq!(two(-22.0), 192.0);
        assert_eq!(two(-21.9), 166.0);
        let with = |r: (f64, f64, f64, f64)| {
            let p = layout(&[plain("X")], &[Some(100.0)], &[r], 200.0, 400.0, m);
            right_of(&p[0])
        };
        // 上下：框在 90..110，框距 2 → 別的框要在 88 以上結束、112 以下開始才不算疊到
        assert_eq!(with((150.0, 200.0, 112.0, 130.0)), 192.0);
        assert_eq!(with((150.0, 200.0, 111.9, 130.0)), 144.0);
        assert_eq!(with((150.0, 200.0, 60.0, 88.0)), 192.0);
        assert_eq!(with((150.0, 200.0, 60.0, 88.1)), 144.0);
        // 左右：剛好貼在框的左緣（172）或右緣（192）外面不算
        assert_eq!(with((100.0, 172.0, 95.0, 105.0)), 192.0);
        assert_eq!(with((100.0, 172.1, 95.0, 105.0)), 94.0);
        assert_eq!(with((192.0, 200.0, 95.0, 105.0)), 192.0);
        assert_eq!(with((191.9, 200.0, 95.0, 105.0)), 185.9);
    }

    #[test]
    fn snap_price_rounds_to_tick_and_stays_inside_limits() {
        assert_eq!(snap_price(100.56, 0.5, None, None), 100.5);
        assert_eq!(snap_price(100.76, 0.5, None, None), 101.0);
        assert_eq!(snap_price(100.56, 0.05, None, None), 100.55);
        // 漲停 110、跌停 90.1：超過就停在界線；界線不在檔位上（90.1，檔位 0.5）往裡面取 90.5
        assert_eq!(snap_price(123.0, 0.5, Some(90.1), Some(110.0)), 110.0);
        assert_eq!(snap_price(80.0, 0.5, Some(90.1), Some(110.0)), 90.5);
        assert_eq!(snap_price(109.9, 0.5, Some(90.1), Some(109.8)), 109.5);
        // 界線剛好在檔位上、但除出來差一點點（33.3 / 0.05 = 665.9999…）也要取得到
        assert_eq!(snap_price(40.0, 0.05, None, Some(33.3)), 33.3);
        assert_eq!(snap_price(20.0, 0.05, Some(33.3), None), 33.3);
        // 0.28 / 0.01 = 28.000000000000004：不能被往上進成 29 檔
        assert_eq!(snap_price(0.1, 0.01, Some(0.28), None), 0.28);
        assert_eq!(snap_price(123.4, 0.0, Some(90.0), Some(110.0)), 110.0);
    }

    /// 圖區比一個框還矮（副圖被拖到很小）也不能當掉
    #[test]
    fn tiny_pane_does_not_panic() {
        let l = TradeLine {
            price: 1.0,
            color: "#fff".into(),
            dashed: false,
            text: "A".into(),
            quantity: String::new(),
            actions: vec![],
            alert: false,
            handle: false,
            series: Source::Candles,
        };
        let p = layout(&[l], &[Some(3.0)], &[], 200.0, 5.0, &FixedWidthMeasurer);
        assert_eq!(p[0].box_y, 10.0);
    }

    fn styled(
        lines: &[TradeLine],
        styles: &[TradeLineStyle],
        ys: &[Option<f64>],
    ) -> (Vec<Placed>, Vec<crate::render::Prim>) {
        let p = layout_styled(lines, styles, ys, &[], 400.0, 300.0, &FixedWidthMeasurer);
        let scope = Scope {
            bitmap_width: 400.0,
            bitmap_height: 300.0,
            horizontal_pixel_ratio: 1.0,
            vertical_pixel_ratio: 1.0,
        };
        let mut ctx = Canvas::default();
        draw_styled(&mut ctx, &scope, lines, styles, &p, 400.0, "bg");
        (p, ctx.prims)
    }

    /// 線型、空心數量框、小牌：沒給樣式的線照舊
    #[test]
    fn styles_line_dash_hollow_quantity_and_badge() {
        use crate::render::{PathOp, Prim};
        let line = |dashed: bool| TradeLine {
            dashed,
            quantity: "Q".into(),
            actions: vec!["X".into()],
            ..plain("T")
        };
        let lines = [line(true), line(true), line(false), line(false), line(true)];
        let st = |line_style| TradeLineStyle {
            line_style,
            ..Default::default()
        };
        let styles = [
            st(Some(LineStyle::Solid)),
            st(Some(LineStyle::SparseDotted)),
            st(Some(LineStyle::Dashed)),
            TradeLineStyle {
                hollow_quantity: true,
                badge: Some(("PP".into(), "#a855f7".into())),
                ..Default::default()
            },
        ];
        let ys = [
            Some(30.0),
            Some(80.0),
            Some(130.0),
            Some(180.0),
            Some(230.0),
        ];
        let (p, prims) = styled(&lines, &styles, &ys);
        let dashes: Vec<Vec<f64>> = (prims.iter())
            .filter_map(|q| match q {
                Prim::Stroke { path, dash, .. } if matches!(path[0], PathOp::MoveTo(..)) => {
                    Some(dash.clone())
                }
                _ => None,
            })
            .collect();
        // 實線、疏點線（1、4）、指定虛線＝原本的 4、3；沒指定的照 dashed：第 4 條實線、第 5 條（沒有樣式）虛線
        assert_eq!(
            dashes,
            [
                vec![],
                vec![1.0, 4.0],
                vec![4.0, 3.0],
                vec![],
                vec![4.0, 3.0]
            ]
        );
        // 第 4 條：〔Q 空心〕〔T〕〔PP 小牌〕 10 〔X〕，貼右緣 8；每顆寬 20（字 6.6 + 12 不到框高）、小牌 13.2 + 12 = 25.2
        let b = &p[3].boxes;
        let got: Vec<_> = (b.iter())
            .map(|b| (b.part, b.text.as_str(), b.solid, b.color.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                (TradeLinePart::Quantity, "Q", false, None),
                (TradeLinePart::Text, "T", false, None),
                (TradeLinePart::Text, "PP", true, Some("#a855f7")),
                (TradeLinePart::Action(0), "X", false, None),
            ]
        );
        assert!((b[3].x - 372.0).abs() < 1e-9 && (b[2].x - (372.0 - 10.0 - 25.2)).abs() < 1e-9);
        assert!((b[1].x - (b[2].x - 2.0 - 20.0)).abs() < 1e-9);
        // 沒給樣式的第 5 條：數量框照舊實心、沒有小牌
        let last: Vec<_> = p[4].boxes.iter().map(|b| (b.part, b.solid)).collect();
        assert_eq!(
            last,
            [
                (TradeLinePart::Quantity, true),
                (TradeLinePart::Text, false),
                (TradeLinePart::Action(0), false)
            ]
        );
        // 小牌用自己的顏色實心畫、字挑白；點它算點到文字框
        let fills: Vec<&str> = (prims.iter())
            .filter_map(|q| match q {
                Prim::Fill { color, .. } => Some(color.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(fills.iter().filter(|c| **c == "#a855f7").count(), 1);
        let at = prims
            .iter()
            .position(|q| matches!(q, Prim::Fill { color, .. } if color == "#a855f7"))
            .unwrap();
        assert!(
            matches!(&prims[at + 1], Prim::Text { text, color, .. } if text == "PP" && color == "#ffffff"),
            "{:?}",
            prims[at + 1]
        );
        assert_eq!(hit(&p, b[2].x + 1.0, 180.0), Some((3, TradeLinePart::Text)));
        // 框的上下 10 內才算；右緣那一點不算這顆（落在框距上，算點到線）
        assert_eq!(hit(&p, b[2].x + 1.0, 189.9), Some((3, TradeLinePart::Text)));
        assert_eq!(hit(&p, b[2].x + 1.0, 191.0), None);
        assert_eq!(
            hit(&p, b[1].x + 20.0, 180.0),
            Some((3, TradeLinePart::Line))
        );
        // 沒有樣式的 `draw` 跟空樣式的 `draw_styled` 畫出來一樣
        let scope = Scope {
            bitmap_width: 400.0,
            bitmap_height: 300.0,
            horizontal_pixel_ratio: 1.0,
            vertical_pixel_ratio: 1.0,
        };
        let plain_p = layout(&lines, &ys, &[], 400.0, 300.0, &FixedWidthMeasurer);
        let (mut a, mut b) = (Canvas::default(), Canvas::default());
        draw(&mut a, &scope, &lines, &plain_p, 400.0, "bg");
        draw_styled(&mut b, &scope, &lines, &[], &plain_p, 400.0, "bg");
        assert!(!a.prims.is_empty());
        assert_eq!(a.prims, b.prims);
    }

    /// 一組線的串接線、圓點把手、可調的命中範圍
    #[test]
    fn styles_group_connector_and_dot_handle() {
        use crate::render::{PathOp, Prim};
        let h = TradeLine {
            handle: true,
            color: "#111".into(),
            ..plain("AAAA")
        };
        let lines = [h.clone(), plain("B"), plain("C"), plain("D"), plain("E")];
        let g = |group| TradeLineStyle {
            group,
            ..Default::default()
        };
        let styles = [
            TradeLineStyle {
                handle_radius: Some(24.0),
                ..g(Some(7))
            },
            g(None),
            g(Some(7)),
            g(Some(9)),
            g(Some(9)),
        ];
        let ys = [
            Some(50.0),
            Some(100.0),
            Some(150.0),
            Some(200.0),
            Some(250.0),
        ];
        let (p, prims) = styled(&lines, &styles, &ys);
        // 第 1 條：圓點（直徑 48）＋「AAAA」38.4：左緣 392 − 38.4 − 2 − 48
        let dot = &p[0].boxes[0];
        assert_eq!((dot.part, dot.radius), (TradeLinePart::Line, Some(24.0)));
        assert!((dot.x - 303.6).abs() < 1e-9 && dot.w == 48.0);
        let arcs: Vec<_> = (prims.iter())
            .filter_map(|q| match q {
                Prim::Fill { path, color } => match path[0] {
                    PathOp::Arc(x, y, r, ..) => Some((x, y, r, color.as_str())),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        assert_eq!(arcs.len(), 1);
        assert!((arcs[0].0 - 327.6).abs() < 1e-9);
        assert_eq!((arcs[0].1, arcs[0].2, arcs[0].3), (50.0, 24.0, "#111"));
        // 圓點照圓判斷：圓心上下 24 內點得到（框只有上下 10），角落點不到
        assert_eq!(hit(&p, 327.6, 73.9), Some((0, TradeLinePart::Line)));
        assert_eq!(hit(&p, 327.6, 26.1), Some((0, TradeLinePart::Line)));
        assert_eq!(hit(&p, 304.0, 72.0), None);
        assert_eq!(hit(&p, 327.6, 75.0), None);
        // 組 7（第 1、3 條）：框左緣最小 303.6 往左 6 → 297.5，從 50 到 150；只有一條的組 9 不畫
        let vertical: Vec<_> = (prims.iter())
            .filter_map(|q| match q {
                Prim::Stroke { path, color, .. } => match path[..] {
                    [PathOp::MoveTo(x0, y0), PathOp::LineTo(x1, y1)] if x0 == x1 => {
                        Some((x0, y0, y1, color.as_str()))
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect();
        // 組 9（第 4、5 條，前面有別組的線）：框左緣 372 往左 6 → 366.5；一組只畫一次
        assert_eq!(
            vertical,
            [(297.5, 50.0, 150.0, "#111"), (366.5, 200.0, 250.0, "#000")]
        );
        // 只有一條的組不畫
        let (_, one) = styled(&lines[..1], &styles[..1], &ys[..1]);
        assert!(!one.iter().any(|q| matches!(q, Prim::Stroke { path, .. }
            if matches!(path[..], [PathOp::MoveTo(x0, _), PathOp::LineTo(x1, _)] if x0 == x1))));
        // 離線多近算點到：預設 7，手機可以放寬
        assert_eq!(hit(&p, 10.0, 108.0), None);
        assert_eq!(
            hit_within(&p, 10.0, 108.0, 12.0),
            Some((1, TradeLinePart::Line))
        );
        assert_eq!(hit_within(&p, 10.0, 112.1, 12.0), None);
        // 兩條一樣近時不會跳去更遠的那條
        assert_eq!(hit_within(&p, 10.0, 130.0, 40.0).map(|h| h.0), Some(2));
    }
}
