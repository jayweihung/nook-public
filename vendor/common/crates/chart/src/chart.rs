//! 一張 K 線圖：一個圖區、右側價格軸、時間軸、一個 K 棒數列。
//! 對應 lightweight-charts 的 ChartWidget（版面）＋ChartModel＋Pane＋Series＋pane views 裡算圖的部分。
//!
//! 用法跟 lightweight-charts 一樣分「改狀態」和「畫一個 frame」：
//! set_data／update 立刻生效；scroll_to_position／set_bar_spacing／fit_content 等排進佇列，
//! render() 時先重排版面（ChartWidget._adjustSizeImpl）、再套用佇列（_applyTimeScaleInvalidations）、再畫。

use crate::formatters::{Formatter, IPriceFormatter};
use crate::helpers::color::contrast_colors;
use crate::model::horz_scale_time::weight;
use crate::model::horz_scale_time::{HorzTime, Locale, TimeFormatter};
use crate::model::price_range::PriceRange;
use crate::model::price_scale::{PriceScale, PriceScaleOptions, PriceSource};
use crate::model::time_scale::{TimeScale, TimeScaleOptions};
use crate::render::axis_pills::{self, Pill};
use crate::render::candlesticks::{self, CandlestickItem, CandlesticksData};
use crate::render::drawings;
pub use crate::render::drawings::{Drawing, DrawingKind, DrawingPoint, DrawingStyle};
use crate::render::grid::{self, GridData};
use crate::render::histogram::{self, HistogramData, HistogramItem};
use crate::render::horizontal_line::{self, HorizontalLineData};
use crate::render::line::{self as line_render, LineData, LinePoint};
use crate::render::markers;
pub use crate::render::markers::MarkerShape;
use crate::render::marks::{self, MarkData};
use crate::render::price_axis_view::{self, LabelData, RendererOptions};
use crate::render::text::{
    make_font, measure_text, y_mid_correction, TextMeasurer, DEFAULT_FONT_FAMILY,
};
use crate::render::trade_lines;
pub use crate::render::trade_lines::{TradeLine, TradeLinePart, TradeLineStyle};
use crate::render::volume_profile;
pub use crate::render::volume_profile::{VolumeProfile, VpLevel, VpMode};
use crate::render::{Canvas, LineStyle, Prim, Scope, TextAlign, TextBaseline};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub time: HorzTime,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    /// 成交量（張）。沒開 ChartOptions.volume 時不用。
    pub volume: f64,
}

/// 主價格軸上的直方圖（HistogramSeries；外資買賣超這類），值逐根對齊時間點。
/// 不顯示最新值標籤和價格線。
#[derive(Clone, Debug)]
pub struct Histogram {
    /// None 是這根沒有值
    pub values: Vec<Option<f64>>,
    /// 每根的顏色；None 或超出長度就用 options.color
    pub colors: Vec<Option<String>>,
    pub options: HistogramOptions,
}

#[derive(Clone, Debug)]
pub struct HistogramOptions {
    pub color: String,
    /// 柱子從這個值畫起（預設 0）
    pub base: f64,
    /// 價格軸刻度用的格式（排第一的數列決定）
    pub price_format: Formatter,
    /// 價格軸上的最新值標籤（畫面右緣那根）；lightweight-charts 預設 true，這裡預設 false
    pub last_value_visible: bool,
    /// 圖區裡最新值的虛線（整條最後一根）；lightweight-charts 預設 true，這裡預設 false
    pub price_line_visible: bool,
    /// 數列標題：圖區貼價格軸、跟最新值同高的標籤（最新值關掉也畫）；空字串不畫
    pub title: String,
    /// 掛在左側價格軸（`priceScaleId: 'left'`）；要畫出左軸另開 `ChartOptions.left_price_scale.visible`
    pub left_scale: bool,
    /// 掛在自訂名字的疊加價格軸（同 LineOptions.overlay_scale）
    pub overlay_scale: Option<OverlayScale>,
}

impl Default for HistogramOptions {
    fn default() -> Self {
        Self {
            color: "#26a69a".into(),
            base: 0.0,
            price_format: Formatter::price(2, 0.01),
            last_value_visible: false,
            price_line_visible: false,
            title: String::new(),
            left_scale: false,
            overlay_scale: None,
        }
    }
}

/// 自訂名字的疊加價格軸（priceScaleId 不是 right／left 的那種；網站本益比河流 'pe-river'、個股期貨卡 vol_N）：
/// 看不見、同名的數列共用、自己自動縮放，上下留白照 scaleMargins（同名的取第一個數列給的）
#[derive(Clone, Debug, PartialEq)]
pub struct OverlayScale {
    pub id: String,
    pub margin_top: f64,
    pub margin_bottom: f64,
}

/// 一條線（均線等，LineSeries），畫在主價格軸、參與自動縮放。數值由後端算好。
#[derive(Clone, Debug)]
pub struct Line {
    /// 跟 K 棒逐根對齊；None 是這根沒有值（例如均線開頭）
    pub values: Vec<Option<f64>>,
    pub options: LineOptions,
}

/// LineStyleOptions 用到的部分。不顯示最新值標籤和價格線（lastValueVisible／priceLineVisible = false）。
#[derive(Clone, Debug)]
pub struct LineOptions {
    pub color: String,
    pub width: f64,
    pub style: LineStyle,
    pub crosshair_marker_visible: bool,
    pub crosshair_marker_radius: f64,
    pub crosshair_marker_border_width: f64,
    /// 空字串＝圖的背景色
    pub crosshair_marker_border_color: String,
    /// 空字串＝線的顏色
    pub crosshair_marker_background_color: String,
    /// 價格軸刻度用的格式（排第一的數列決定）
    pub price_format: Formatter,
    /// 價格軸上的最新值標籤（畫面右緣那根；網站指標副圖都開）
    pub last_value_visible: bool,
    /// 圖區裡最新值的虛線（整條最後一個值；網站指標副圖沒關，所以有）
    pub price_line_visible: bool,
    /// 數列標題（同 HistogramOptions.title）
    pub title: String,
    /// 畫在成交量的疊加價格軸（網站量均線 `priceScaleId: 'volume'`）；沒開成交量就不畫
    pub volume_scale: bool,
    /// 每個點畫實心圓（pointMarkersVisible，網站 ETF 規模、單位數、受益人數），半徑 線寬/2+2
    pub point_markers_visible: bool,
    /// pointMarkersRadius（網站債券殖利率卡 4）；None 照預設 線寬/2+2
    pub point_markers_radius: Option<f64>,
    /// 掛在左側價格軸（同 HistogramOptions.left_scale）
    pub left_scale: bool,
    /// 掛在自訂名字的疊加價格軸（優先於 left_scale、volume_scale）
    pub overlay_scale: Option<OverlayScale>,
    /// 有給就是面積圖（AreaSeries）：線下到圖區底填垂直漸層，線的顏色是 `color`
    pub area: Option<AreaFill>,
    /// 有給就是基線圖（BaselineSeries，優先於 area）：線和填色在基準值上下用兩組顏色，`color` 不用。
    /// shortcut: 線上的點（point_markers_visible）還是用 `color`，網站基線圖沒開點
    pub baseline: Option<BaselineStyle>,
    /// 每個點自己的顏色（LineData.color，網站 Supertrend）：跟 values 對齊，None 或空＝`color`。
    /// 照 LWC walkLine：一段線用左邊那點的顏色。shortcut: 十字線圓點、最新值標籤、線上的點還是用 `color`
    pub point_colors: Vec<Option<String>>,
    /// 階梯線（LineType.WithSteps，三率每季一段）：先橫到下一點再直上下。shortcut: 面積圖、命中測試還是照直線
    pub steps: bool,
    /// 中間缺值（None）的地方斷開，不連過去（期貨 OI 月份分布、基差：沒資料的日子不要畫成有）；預設 false＝
    /// lightweight-charts 原樣（直接連）。斷開後只剩一個點的那段照 LWC 畫成一小段。
    /// shortcut: 開了爆量裁切（spike net）的線不斷；命中測試、十字線照舊
    pub break_on_gap: bool,
}

/// 基線圖（BaselineStyleOptions，baseValue 只有 price）；預設同 lightweight-charts：上綠下紅、基準 0
#[derive(Clone, Debug)]
pub struct BaselineStyle {
    pub base_value: f64,
    pub top_line_color: String,
    pub bottom_line_color: String,
    pub top_fill_color1: String,
    pub top_fill_color2: String,
    pub bottom_fill_color1: String,
    pub bottom_fill_color2: String,
}

impl Default for BaselineStyle {
    fn default() -> Self {
        Self {
            base_value: 0.0,
            top_line_color: "rgba(38, 166, 154, 1)".into(),
            bottom_line_color: "rgba(239, 83, 80, 1)".into(),
            top_fill_color1: "rgba(38, 166, 154, 0.28)".into(),
            top_fill_color2: "rgba(38, 166, 154, 0.05)".into(),
            bottom_fill_color1: "rgba(239, 83, 80, 0.05)".into(),
            bottom_fill_color2: "rgba(239, 83, 80, 0.28)".into(),
        }
    }
}

/// 面積圖的填色（AreaStyleOptions 的 topColor／bottomColor）：漸層從圖區頂到底
#[derive(Clone, Debug, Default)]
pub struct AreaFill {
    pub top_color: String,
    pub bottom_color: String,
    /// invertFilledArea：填線上方（到圖區頂）而不是線下方；網站策略回撤圖
    pub invert: bool,
}

impl LineOptions {
    /// 某個值的顏色（barColorer 的 barColor：最新值標籤、價格線、十字線圓點用）；基線圖看在基準值上還是下
    fn bar_color(&self, v: f64) -> &str {
        match &self.baseline {
            Some(b) if v >= b.base_value => &b.top_line_color,
            Some(b) => &b.bottom_line_color,
            None => &self.color,
        }
    }

    fn points_radius(&self) -> Option<f64> {
        self.point_markers_visible
            .then(|| self.point_markers_radius.unwrap_or(self.width / 2.0 + 2.0))
    }

    /// 網站技術分析頁的疊加線樣式，key 就是後端 API 的欄位名：
    /// `sma_5`、`sma_10`（點線）、`sma_20`、`sma_60`、`sma_120`（虛線）；
    /// `bb_upper`、`bb_middle`、`bb_lower`（布林通道）；`ema_12`、`ema_26`、`ema_50`、`ema_200`；
    /// `ichimoku_conversion`、`ichimoku_base`、`ichimoku_leading_a`、`ichimoku_leading_b`。
    /// 都是線寬 1、十字線不畫圓點。其他 key 回 None。
    pub fn quarktech_overlay(key: &str) -> Option<Self> {
        use LineStyle::{Dashed, Dotted, Solid};
        let (color, style) = match key {
            "sma_5" => ("#9c27b0", Dotted),
            "sma_10" => ("#00bcd4", Dotted),
            "sma_20" => ("#2196f3", Dashed),
            "sma_60" => ("#4caf50", Dashed),
            "sma_120" => ("#ff9800", Dashed),
            "bb_upper" | "bb_lower" => ("#9e9e9e", Dashed),
            "bb_middle" => ("#2196f3", Solid),
            "ema_12" => ("#9c27b0", Dotted),
            "ema_26" => ("#00bcd4", Dotted),
            "ema_50" => ("#4caf50", Solid),
            "ema_200" => ("#ff9800", Solid),
            "ichimoku_conversion" => ("#2196f3", Solid),
            "ichimoku_base" => ("#ef5350", Solid),
            "ichimoku_leading_a" => ("#26a69a", Solid),
            "ichimoku_leading_b" => ("#ef535080", Solid),
            _ => return None,
        };
        Some(Self {
            style,
            crosshair_marker_visible: false,
            ..Self::moving_average(color)
        })
    }

    /// 網站個股頁（法人籌碼 `InstitutionalInvestorsChart`）股價圖的均線，顏色照 `institutionalChartUtils.ts` 的
    /// `MA_COLORS`：`sma_5`、`sma_10`、`sma_20`、`sma_60`、`sma_120`，實線、線寬 1、十字線有圓點
    /// （跟技術分析頁的 `quarktech_overlay` 不同）。其他 key 回 None。
    pub fn quarktech_stock_ma(key: &str) -> Option<Self> {
        let color = match key {
            "sma_5" => "#a855f6",
            "sma_10" => "#06b6d4",
            "sma_20" => "#3b82f6",
            "sma_60" => "#22c55e",
            "sma_120" => "#f97316",
            _ => return None,
        };
        Some(Self::moving_average(color))
    }

    /// 網站大盤頁（`IndexChart.tsx`）的疊加線，key 是後端 API 的欄位名：
    /// `sma_N`（實線）、`ema_N`（虛線），N 是 5、10、20、60、120、240，顏色照 `MA_COLOR_BY_PERIOD`（其他週期 `#888888`）；
    /// `bb_upper`、`bb_lower`（實線）、`bb_middle`（點線）；`vwap`（線寬 2）；`vol_ma_20`（畫在成交量軸、十字線不畫圓點）。
    /// 都沒有最新值標籤和價格線（網站用膠囊）。其他 key 回 None。
    pub fn quarktech_index(key: &str) -> Option<Self> {
        use LineStyle::{Dashed, Dotted, Solid};
        let (kind, n) = key.rsplit_once('_').unwrap_or((key, ""));
        let ma = |style| {
            let color = match n {
                "5" => "#f59e0b",
                "10" => "#22c55e",
                "20" => "#3b82f6",
                "60" => "#a855f7",
                "120" => "#ec4899",
                "240" => "#f97316",
                _ => "#888888",
            };
            (color, 1.0, style)
        };
        let (color, width, style) = match (kind, key) {
            (_, "vol_ma_20") => {
                return Some(Self {
                    volume_scale: true,
                    crosshair_marker_visible: false,
                    ..Self::moving_average("#22d3ee")
                })
            }
            (_, "bb_upper" | "bb_lower") => ("#94a3b8", 1.0, Solid),
            (_, "bb_middle") => ("#94a3b8", 1.0, Dotted),
            (_, "vwap") => ("#B388FF", 2.0, Solid),
            ("sma", _) if n.parse::<u32>().is_ok() => ma(Solid),
            ("ema", _) if n.parse::<u32>().is_ok() => ma(Dashed),
            _ => return None,
        };
        Some(Self {
            width,
            style,
            ..Self::moving_average(color)
        })
    }

    /// 均線：線寬 1，其他同 lightweight-charts 預設
    pub fn moving_average(color: &str) -> Self {
        Self {
            color: color.into(),
            width: 1.0,
            style: LineStyle::Solid,
            crosshair_marker_visible: true,
            crosshair_marker_radius: 4.0,
            crosshair_marker_border_width: 2.0,
            crosshair_marker_border_color: String::new(),
            crosshair_marker_background_color: String::new(),
            price_format: Formatter::price(2, 0.01),
            last_value_visible: false,
            price_line_visible: false,
            title: String::new(),
            volume_scale: false,
            point_markers_visible: false,
            point_markers_radius: None,
            left_scale: false,
            overlay_scale: None,
            area: None,
            baseline: None,
            point_colors: Vec::new(),
            steps: false,
            break_on_gap: false,
        }
    }
}

/// K 棒上的價格線（createPriceLine，PriceLineOptions）：漲跌停、成本、昨收這類水平線。
/// `axis_label_visible` 關掉時價格軸標籤和標題都不畫（lightweight-charts 同）。
/// shortcut: 命中距離固定 7（hitTestTolerance 預設）
#[derive(Clone, Debug)]
pub struct PriceLine {
    pub price: f64,
    pub color: String,
    pub line_width: f64,
    pub line_style: LineStyle,
    pub line_visible: bool,
    pub axis_label_visible: bool,
    /// 圖區裡、貼著價格軸的標籤文字；空字串不畫
    pub title: String,
    /// 空字串＝`color`
    pub axis_label_color: String,
    /// 空字串＝跟背景色對比的黑或白
    pub axis_label_text_color: String,
    /// 自動縮放把這個價格算進去（網站 KLineSeries 的 autoscaleInfoProvider，漲跌停線不跑出畫面）；
    /// lightweight-charts 本身沒有這個選項，預設 false；只對掛在 K 棒的有用
    pub autoscale: bool,
    /// 掛在哪個數列（series.createPriceLine）：用它的價格軸和格式，標籤排在它的最新值後面；預設 K 棒。
    /// 副圖的 0 軸（網站 SSF、ETF 淨申購）掛在直方圖或線上
    pub series: Source,
}

impl Default for PriceLine {
    /// priceLineOptionsDefaults
    fn default() -> Self {
        Self {
            price: 0.0,
            color: "#FF0000".into(),
            line_width: 1.0,
            line_style: LineStyle::Dashed,
            line_visible: true,
            axis_label_visible: true,
            title: String::new(),
            axis_label_color: String::new(),
            axis_label_text_color: String::new(),
            autoscale: false,
            series: Source::Candles,
        }
    }
}

/// 成交量：疊加價格軸（priceScaleId ''）上的直方圖（HistogramSeries），柱子顏色跟當根漲跌。
/// 不顯示最新量標籤和量的價格線（lastValueVisible／priceLineVisible = false）。
#[derive(Clone, Debug)]
pub struct VolumeOptions {
    pub up_color: String,
    pub down_color: String,
    /// Some：跟前一根收盤比（網站做法），一樣或第一根用這個顏色；None：跟當根開盤比（收 >= 開算漲）
    pub flat_color: Option<String>,
    /// 疊加價格軸的 scaleMargins
    pub scale_margin_top: f64,
    pub scale_margin_bottom: f64,
}

/// CandlestickStyleOptions＋SeriesOptionsCommon 裡用到的；預設值同 lightweight-charts。
#[derive(Clone, Debug)]
pub struct CandlestickOptions {
    pub up_color: String,
    pub down_color: String,
    pub wick_visible: bool,
    pub border_visible: bool,
    pub border_up_color: String,
    pub border_down_color: String,
    pub wick_up_color: String,
    pub wick_down_color: String,
    pub last_value_visible: bool,
    pub price_line_visible: bool,
    pub price_line_width: f64,
    /// 空字串＝用最後一根的顏色
    pub price_line_color: String,
    pub price_line_style: LineStyle,
    pub price_precision: u32,
    pub price_min_move: f64,
    /// 有給就取代 `Formatter::price(price_precision, price_min_move)`（價格軸、十字線、最新價標籤）；
    /// App 的千分位、不要 .00 用 `Formatter::custom(min_move, |v| qt_core::chips::thousands(v, 0))`。刻度間距仍照 price_min_move
    pub price_format: Option<Formatter>,
}

impl Default for CandlestickOptions {
    fn default() -> Self {
        Self {
            up_color: "#26a69a".into(),
            down_color: "#ef5350".into(),
            wick_visible: true,
            border_visible: true,
            border_up_color: "#26a69a".into(),
            border_down_color: "#ef5350".into(),
            wick_up_color: "#26a69a".into(),
            wick_down_color: "#ef5350".into(),
            last_value_visible: true,
            price_line_visible: true,
            price_line_width: 1.0,
            price_line_color: String::new(),
            price_line_style: LineStyle::Dashed,
            price_precision: 2,
            price_min_move: 0.01,
            price_format: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct GridLineOptions {
    pub visible: bool,
    pub color: String,
    pub style: LineStyle,
}

#[derive(Clone, Debug)]
pub struct ChartOptions {
    pub locale: Locale,
    pub font_size: f64,
    pub font_family: String,
    pub text_color: String,
    pub background: String,
    pub grid_vert: GridLineOptions,
    pub grid_horz: GridLineOptions,
    pub time_scale: TimeScaleOptions,
    pub right_price_scale: PriceScaleOptions,
    /// 左側價格軸（leftPriceScale），預設不畫；掛上去的數列見 `LineOptions.left_scale`
    pub left_price_scale: PriceScaleOptions,
    pub candlestick: CandlestickOptions,
    /// None＝不畫成交量
    pub volume: Option<VolumeOptions>,
    /// localization.dateFormat（十字線時間標籤的日期）
    pub date_format: String,
    /// localization.timeFormatter（十字線時間標籤；有給就不看 date_format）
    pub time_formatter: Option<TimeFormatter>,
    pub crosshair: CrosshairOptions,
    /// 游標停在哪個數列上，那個數列移到最上面畫（hoveredSeriesOnTop）
    pub hovered_series_on_top: bool,
    pub pixel_ratio: f64,
    /// App 用（網站沒有，預設 false）：標記的字跟別的字、形狀疊到，或（K 棒上下的標記）碰到 K 棒高低、線，就往外移一行
    /// （上方的往上、其他往下），移 3 行還碰到或出了圖區上下就不畫字；左右超出圖區的往內推
    pub marker_text_spread: bool,
    /// App 用（網站沒有，預設 None）：標記的字底下先塗這個色的圓角底（通常是圖的背景色），而且標記改到所有線畫完才畫，
    /// 字不被均線、K 棒蓋住、也不跟後面的線混在一起（TradingView 的標籤是這樣）。lightweight-charts 是字直接畫、畫在 K 棒那層
    pub marker_text_background: Option<String>,
    /// App 用（網站沒有，預設 false）：時間軸標籤超出左右邊就推回來（lightweight-charts 只在 fixLeftEdge／fixRightEdge 時推，捲到中間會被切成「月」）
    pub time_labels_inside: bool,
    /// App 用（網站沒有，預設 None）：直方圖有一兩根特別大（分時量的開盤、收盤競價、副圖外資買賣超）時截頂。上限＝去掉最大兩根後的最大值 ×1.3，
    /// 負的那邊同樣看絕對值截底；這個 pane 的直方圖都用同一組上下限；超過的貼頂（底）、緣上留 2px 缺口，
    /// 最大那根旁標「格式化的值＋這個字」（例如 " 張 ↑"；截底那根的 ↑ 換成 ↓）
    pub spike_label: Option<String>,
    /// 預設 false＝每邊只標最大那根；true＝超過上限的每根都標（上限的算法讓每邊最多兩根），字疊到就換邊或往圖中間移一行
    pub spike_label_all: bool,
    /// App 用（預設 None；法人買賣超的淨額線）：(第幾條線, 接在截頂數字後面的字，例如 " 淨 ")。這條線跟柱子用同一組上下限，
    /// 不把軸撐開，超出去的在緣上切平，那天的值寫在截頂的數字後面（淨額＝買－賣，線超過時那根柱子一定也超過）
    pub spike_net: Option<(usize, String)>,
    /// App 用（網站沒有，預設 false）：價格軸膠囊只待在價格軸那一欄，比價格軸寬的不寫標題、只寫價格（網站的膠囊會往左伸進圖區、蓋到最新幾根）
    pub pills_in_axis: bool,
    /// App 用（網站沒有，預設 0＝不管）：跟膠囊上下重疊的刻度字不畫，剩下的刻度少於這個數時，從清單最後面（最不重要）的膠囊開始拿掉
    pub pills_min_ticks: usize,
    /// 價格軸膠囊的字級（網站 10px，現價 11px；App 設 11 讓最小字不低於 11px）
    pub pill_font_size: f64,
    /// App 用（網站沒有，預設 false）：價格軸刻度字會被圖區上下緣切掉一截的，往內推到整個字看得到（最多偏半個字高；
    /// lightweight-charts 照畫、露出半個字）。矮的副圖最上、最下的刻度常常剛好在邊上，不畫的話只剩中間一個
    pub price_labels_inside: bool,
    /// App 用（網站沒有，預設 false）：pills_min_ticks 拿掉的膠囊改畫在圖區裡（標題照寫），右軸的從價格軸旁往左讓開
    /// K 棒、線、量柱、標記；不然那條價格線只剩一條沒標籤的虛線
    pub dropped_pills_in_pane: bool,
    /// App 用（預設 false）：放不進價格軸的膠囊不畫進圖區。給值已經寫在資訊列的矮副圖：畫進去只會蓋住最新幾根線
    pub hide_dropped_pills: bool,
    /// App 用（網站沒有，預設 false）：相鄰兩個刻度不能都被膠囊蓋住（每兩個看得到的刻度中間最多藏一個），不然從清單最後面拿掉膠囊。
    /// 膠囊擠在現價附近時，那一段至少還看得出一格多少（pills_min_ticks 只管總數，留下的常是最上最下幾個）
    pub pills_keep_alternate_ticks: bool,
}

/// 圖區裡的數列，順序就是加入順序：K 棒 → 成交量 → 直方圖 → 線
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Candles,
    Volume,
    Histogram(usize),
    Line(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CrosshairMode {
    Normal,
    /// 吸到收盤價
    #[default]
    Magnet,
    Hidden,
    /// 吸到開高低收裡最近的
    MagnetOhlc,
}

#[derive(Clone, Debug)]
pub struct CrosshairLineOptions {
    pub color: String,
    pub width: f64,
    pub style: LineStyle,
    pub visible: bool,
    pub label_visible: bool,
    pub label_background_color: String,
}

/// CrosshairOptions；預設值同 crosshair-options-defaults.ts。
#[derive(Clone, Debug)]
pub struct CrosshairOptions {
    pub mode: CrosshairMode,
    pub vert_line: CrosshairLineOptions,
    pub horz_line: CrosshairLineOptions,
}

impl Default for CrosshairOptions {
    fn default() -> Self {
        let line = CrosshairLineOptions {
            color: "#9598A1".into(),
            width: 1.0,
            style: LineStyle::LargeDashed,
            visible: true,
            label_visible: true,
            label_background_color: "#131722".into(),
        };
        Self {
            mode: CrosshairMode::Magnet,
            vert_line: line.clone(),
            horz_line: line,
        }
    }
}

/// 十字線目前的位置（Crosshair 的 _index、_price）。x、y 每個 frame 用當下的版面重算
/// （lightweight-charts 在版面或捲動變動後也會用 index、price 重算）。
#[derive(Clone, Copy, Debug)]
struct CrosshairState {
    index: i64,
    price: f64,
}

impl Default for ChartOptions {
    fn default() -> Self {
        let grid = GridLineOptions {
            visible: true,
            color: "#D6DCDE".into(),
            style: LineStyle::Solid,
        };
        Self {
            locale: Locale::EnUs,
            font_size: 12.0,
            font_family: DEFAULT_FONT_FAMILY.into(),
            text_color: "#191919".into(),
            background: "#FFFFFF".into(),
            grid_vert: grid.clone(),
            grid_horz: grid,
            time_scale: TimeScaleOptions::default(),
            right_price_scale: PriceScaleOptions {
                visible: true,
                ..Default::default()
            },
            left_price_scale: PriceScaleOptions::default(),
            candlestick: CandlestickOptions::default(),
            volume: None,
            date_format: "dd MMM 'yy".into(),
            time_formatter: None,
            crosshair: CrosshairOptions::default(),
            hovered_series_on_top: true,
            pixel_ratio: 1.0,
            marker_text_spread: false,
            marker_text_background: None,
            time_labels_inside: false,
            spike_label: None,
            spike_label_all: false,
            spike_net: None,
            pills_in_axis: false,
            pills_min_ticks: 0,
            pills_keep_alternate_ticks: false,
            pill_font_size: 10.0,
            price_labels_inside: false,
            dropped_pills_in_pane: false,
            hide_dropped_pills: false,
        }
    }
}

/// 排到下一個 frame 才套用的時間軸操作（InvalidateMask 的 timeScaleInvalidations）。
#[derive(Clone, Copy, Debug)]
enum TimeScaleOp {
    FitContent,
    ApplyRange(f64, f64),
    BarSpacing(f64),
    RightOffset(f64),
    Reset,
}

/// 版面：圖區、價格軸、時間軸的大小（CSS 像素）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub pane_width: f64,
    pub pane_height: f64,
    pub price_axis_width: f64,
    pub time_axis_height: f64,
    /// 左側價格軸寬（沒開是 0）。圖區、時間軸從 x = 這個寬度開始，右價格軸接在圖區右邊
    pub left_axis_width: f64,
}

/// 一個 frame 的輸出：各層的圖形清單（座標各自從該層左上角起算）。
#[derive(Clone, Debug)]
pub struct Frame {
    pub layout: Layout,
    pub pane: Vec<Prim>,
    pub price_axis: Vec<Prim>,
    pub time_axis: Vec<Prim>,
    /// 上層（十字線）：畫在對應主層上面，每次先 Clear
    pub pane_top: Vec<Prim>,
    pub price_axis_top: Vec<Prim>,
    pub time_axis_top: Vec<Prim>,
    /// 左側價格軸（寬 layout.left_axis_width，沒開是空的）和它的上層（十字線標籤）
    pub left_axis: Vec<Prim>,
    pub left_axis_top: Vec<Prim>,
    /// 疊層（網站用 DOM 疊在圖上的）：量價分布（set_volume_profile）、價格軸膠囊（set_axis_pills）。
    /// 圖區＋右價格軸的寬 × 圖區高，座標從圖區左上角（左軸不算在內），畫在所有層上面
    pub overlay: Vec<Prim>,
}

/// 風險報酬區（網站模擬器 MergedChart 的 rrZone，畫在 ChartDragOverlay 的 SVG）：進場價到停損、進場價到停利各一塊，
/// 停利（賺）用 K 棒的漲色、停損（賠）用跌色（台股紅賺綠賠，`set_up_down_colors` 換了跟著換），多單空單一樣；
/// 整寬（圖區＋右價格軸）、12% 不透明，疊在圖上面。價格照 `series` 的價格軸換 y
#[derive(Clone, Debug, PartialEq)]
pub struct RrZone {
    pub entry: f64,
    pub stop: Option<f64>,
    pub target: Option<f64>,
    pub series: Source,
}

/// 風險報酬區上的字（TradingView 的 Long／Short Position 工具）：停損那塊、停利那塊各一行（「停損 −6,000（−2.0%）」），
/// 進場價那裡一顆報酬風險比（「1 : 2.5」）。數字由後端試算好傳進來，這裡不算。空字串不畫；那一塊在畫面裡看得到的部分
/// 不到 14px 高也不畫；進場價不在畫面裡時不畫報酬風險比
#[derive(Clone, Debug, PartialEq, Default)]
pub struct RrLabels {
    pub stop: String,
    pub target: String,
    pub ratio: String,
}

/// 量價分布的價值區（網站 VAFillBand）：VAH 到 VAL 之間整個圖區寬一塊淡色底，至少 1px 高。價位由後端給
#[derive(Clone, Debug, PartialEq)]
pub struct ValueArea {
    pub high: f64,
    pub low: f64,
    /// 網站是 accent 的 10%（例如 `rgba(13, 148, 136, 0.1)`）
    pub color: String,
}

/// 堆疊面積的一層（集保 4 級持股比例）：原始值，不用自己累加
#[derive(Clone, Debug)]
pub struct StackedSeries {
    pub values: Vec<Option<f64>>,
    /// 這一層上緣那條線的顏色
    pub line_color: String,
    /// 這一層的填色（要半透明，下面的層才看得到）
    pub fill_color: String,
}

/// 堆疊面積：把幾層原始值換成「一條看不見的 0 線＋每層累加後的線」和「每兩條之間的填色」，
/// App 把線接在自己其他線的後面（`first_line` 是這組第一條線在 `set_lines` 裡的位置）再一起 `set_lines`、`set_bands`。
/// 某一點有一層是 None，那一點整疊都是 None（不拿缺的當 0，免得上面幾層突然掉下來）。
/// 線的順序：0 線、第 1 層、第 1＋2 層…；十字線讀數 App 用原始值，不要讀累加後的線
pub fn stacked_areas(layers: &[StackedSeries], first_line: usize) -> (Vec<Line>, Vec<Band>) {
    let n = layers.iter().map(|l| l.values.len()).max().unwrap_or(0);
    let at = |l: &StackedSeries, i: usize| l.values.get(i).copied().flatten();
    let complete: Vec<bool> = (0..n)
        .map(|i| layers.iter().all(|l| at(l, i).is_some()))
        .collect();
    let mut base = LineOptions::moving_average("rgba(0, 0, 0, 0)");
    base.crosshair_marker_visible = false;
    let mut lines = vec![Line {
        values: complete.iter().map(|&c| c.then_some(0.0)).collect(),
        options: base,
    }];
    let mut sum = vec![0.0; n];
    let mut bands = Vec::new();
    for (k, l) in layers.iter().enumerate() {
        for (i, s) in sum.iter_mut().enumerate() {
            *s += at(l, i).unwrap_or(0.0);
        }
        lines.push(Line {
            values: (0..n).map(|i| complete[i].then_some(sum[i])).collect(),
            options: LineOptions::moving_average(&l.line_color),
        });
        bands.push(Band {
            upper: first_line + k + 1,
            lower: first_line + k,
            color: l.fill_color.clone(),
            color_below: None,
        });
    }
    (lines, bands)
}

/// 價值區在圖區裡的上下緣：切在圖區裡、至少 1px；整塊在圖區下面（上緣 ≥ 圖區高）不畫
fn value_area_rows(a: f64, b: f64, pane_height: f64) -> Option<(f64, f64)> {
    let top = a.min(b).max(0.0);
    let bottom = a.max(b).min(pane_height).max(top + 1.0);
    (top < pane_height).then_some((top, bottom))
}

/// 時間點那顆字的框：左、寬、上緣
type TagBox = (f64, f64, f64);

/// 價格軸旁「＋」的邊長
const AXIS_PLUS: f64 = 18.0;
/// 時間點那顆字的高
const TIME_MARK_H: f64 = 20.0;

/// 某個時間點的直線＋一顆字（「開盤 買進 2,000 股（模擬）」：盤後訊號隔天開盤要執行的目標，沒有價格所以不是橫線）。
/// 畫在疊層：整個圖區高的虛線，字在上緣、實心底。時間比最後一根還晚時畫在最後一根的下一格（K 棒右邊要留空位才看得到）；
/// 幾顆字左右疊到時往下排；交易線的框疊到這顆字會往左讓開
#[derive(Clone, Debug, PartialEq)]
pub struct TimeMark {
    pub time: HorzTime,
    pub text: String,
    pub color: String,
}

/// 兩條線之間填色（App：一目雲、比較圖四分位帶；網站沒有）。`upper`、`lower` 是 `set_lines` 的索引；
/// `upper` 在上面時填 `color`，交叉到下面時填 `color_below`（None＝同 `color`）。兩條都有值的連續那幾段才填。
#[derive(Clone, Debug)]
pub struct Band {
    pub upper: usize,
    pub lower: usize,
    pub color: String,
    pub color_below: Option<String>,
}

/// 一段時間的直條底色，整個 pane 高（網站 CockpitChart 的 insight 高亮帶、回撤水下圖塗最深那幾段）。
/// 兩頭照 `timeToCoordinate`：對到那一根的中心，不在資料上的取右邊最近一根；寬至少 2px。
#[derive(Clone, Debug)]
pub struct TimeBand {
    pub from: HorzTime,
    pub to: HorzTime,
    pub color: String,
}

/// 數列標記的位置（SeriesMarkerBarPosition＋SeriesMarkerPricePosition）
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MarkerPosition {
    AboveBar,
    BelowBar,
    InBar,
    /// 標在指定價位（分時圖大單的成交價）：圖形底邊在價位上；同一根不往外疊，但有字時照 LWC 佔掉上方的位置
    AtPriceTop(f64),
    AtPriceBottom(f64),
    AtPriceMiddle(f64),
}

/// K 棒上的標記（createSeriesMarkers 的 SeriesMarker）：型態箭頭、事件圓點、大單。
/// 要照時間排好；時間不在 K 棒上就標在右邊那根。shortcut: 沒有命中測試、zOrder，要時再加
#[derive(Clone, Debug)]
pub struct SeriesMarker {
    pub time: HorzTime,
    pub position: MarkerPosition,
    pub shape: MarkerShape,
    pub color: String,
    /// 空字串＝沒有字
    pub text: String,
    /// 倍數，lightweight-charts 預設 1
    pub size: f64,
}

/// 價格軸膠囊的值（網站 AxisPills 的 fixedValue／edgeFromAnchorClose／edgePoints）
#[derive(Clone, Debug, PartialEq)]
pub enum PillValue {
    /// 固定價位（漲跌停、昨收、成本…）
    Fixed(f64),
    /// 畫面最右邊那根 K 棒的收盤（現價）
    Close,
    /// set_lines 第幾條線在畫面最右邊那根的值（均線、VWAP；那根沒值就往前找）
    Line(usize),
    /// set_lines 第幾條線最後一個有值的點，不管畫面捲到哪（TradingView 指標的價格軸標籤：拖回歷史也寫最新值）
    LineLast(usize),
}

/// 右側價格軸的膠囊（網站 Technical 的 PriceAxisLabels）：價格照主價格軸換成 y，彼此不重疊、夾在圖區裡。
/// 網站把價格軸最小寬設 100 讓膠囊不蓋到 K 棒：`set_price_axis_min_width(100.0)`。
#[derive(Clone, Debug)]
pub struct AxisPill {
    pub label: String,
    /// 膠囊底色；字的黑白自動挑
    pub color: String,
    pub value: PillValue,
    /// 現價：11px、粗、白框
    pub emphasis: bool,
    /// 細框（昨收、漲跌停這些不會動的價）：底塗這個色（圖的背景，蓋住後面的線），框和字用 `color`；None 是實心
    pub outline_on: Option<String>,
    /// 數字的格式（網站 SubChartPanel 每個 pill 自己的 fmt2／fmt1／OBV 的 K、M）；None 是 AxisPills 的預設（最多兩位小數、去尾 0）
    pub format: Option<Formatter>,
}

/// 十字線所在那根的資料（給左上角的資訊列用；lightweight-charts 的 subscribeCrosshairMove）
#[derive(Clone, Debug, PartialEq)]
pub struct Hovered {
    /// 時間點索引
    pub index: i64,
    pub time: HorzTime,
    /// 這根 K 棒（游標在資料外面時是 None）
    pub bar: Option<Bar>,
    /// 每條線在這根的值，順序同 set_lines
    pub lines: Vec<Option<f64>>,
}

/// render_cursor() 的輸出：只有上層
#[derive(Clone, Debug)]
pub struct CursorFrame {
    pub pane_top: Vec<Prim>,
    pub price_axis_top: Vec<Prim>,
    pub time_axis_top: Vec<Prim>,
    pub left_axis_top: Vec<Prim>,
}

/// 網站（quarktech.org）的深色／淺色主題（index 的 Il／Ll）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    Dark,
    Light,
}

impl ChartOptions {
    /// 舊的台股預設（qt-desktop 在用）：zh-TW、紅漲綠跌、量跟當根開盤比且半透明，其他同 lightweight-charts 預設。
    /// 要跟網站一樣請用 `quarktech()`。`intraday`：分 K 才在十字線時間標籤顯示時分。
    pub fn taiwan(intraday: bool) -> Self {
        let mut o = Self {
            locale: Locale::ZhTw,
            ..Self::default()
        };
        let (up, down) = ("#ef5350", "#26a69a");
        let c = &mut o.candlestick;
        (c.up_color, c.border_up_color, c.wick_up_color) = (up.into(), up.into(), up.into());
        (c.down_color, c.border_down_color, c.wick_down_color) =
            (down.into(), down.into(), down.into());
        o.time_scale.time_visible = intraday;
        o.time_scale.seconds_visible = false;
        o.date_format = "yyyy-MM-dd".into();
        o.volume = Some(VolumeOptions {
            up_color: "rgba(239, 83, 80, 0.5)".into(),
            down_color: "rgba(38, 166, 154, 0.5)".into(),
            flat_color: None,
            scale_margin_top: 0.8,
            scale_margin_bottom: 0.0,
        });
        o
    }

    /// 跟網站個股技術分析頁（/stock/technical/:id，StockAnalysis）的 K 線圖同一套設定：
    /// 紅漲綠跌、K 棒沒外框、不顯示最新價標籤和價格線、量跟前一根收盤比（平盤灰）、
    /// 十字線只有直線而且沒有標籤、價格軸上 5% 下 25% 留白、時間軸兩邊固定。
    /// 語系用 zh-TW（網站用瀏覽器語系）。均線等疊加線用 `LineOptions::quarktech_overlay`（個股頁股價圖用 `quarktech_stock_ma`）。
    pub fn quarktech(theme: Theme) -> Self {
        let (text, grid, border, up, down, flat) = match theme {
            Theme::Dark => (
                "#a1a1aa",
                "rgba(255,255,255,0.07)",
                "rgba(255,255,255,0.08)",
                "#ef5350",
                "#26a69a",
                "#737373",
            ),
            Theme::Light => (
                "#71717a",
                "rgba(0,0,0,0.06)",
                "rgba(0,0,0,0.07)",
                "#dc2626",
                "#16a34a",
                "#a3a3a3",
            ),
        };
        let mut o = Self {
            locale: Locale::ZhTw,
            text_color: text.into(),
            background: "transparent".into(),
            ..Self::default()
        };
        o.grid_vert.color = grid.into();
        o.grid_horz.color = grid.into();
        let crosshair_line = |visible: bool| CrosshairLineOptions {
            color: "#758696".into(),
            width: 1.0,
            style: LineStyle::Dashed,
            visible,
            label_visible: false,
            label_background_color: "#131722".into(),
        };
        o.crosshair = CrosshairOptions {
            mode: CrosshairMode::Magnet,
            vert_line: crosshair_line(true),
            horz_line: crosshair_line(false),
        };
        let ps = &mut o.right_price_scale;
        ps.border_color = border.into();
        ps.scale_margins_top = 0.05;
        ps.scale_margins_bottom = 0.25;
        let ts = &mut o.time_scale;
        ts.border_color = border.into();
        ts.time_visible = true;
        ts.seconds_visible = false;
        ts.fix_left_edge = true;
        ts.fix_right_edge = true;
        ts.lock_visible_time_range_on_resize = true;
        ts.right_bar_stays_on_scroll = true;
        let c = &mut o.candlestick;
        (c.up_color, c.wick_up_color) = (up.into(), up.into());
        (c.down_color, c.wick_down_color) = (down.into(), down.into());
        c.border_visible = false;
        c.last_value_visible = false;
        c.price_line_visible = false;
        o.volume = Some(VolumeOptions {
            up_color: up.into(),
            down_color: down.into(),
            flat_color: Some(flat.into()),
            scale_margin_top: 0.8,
            scale_margin_bottom: 0.0,
        });
        o
    }
}

/// css 顏色進、css 顏色出（`Chart::set_line_paint`）
pub type ColorPaint = std::sync::Arc<dyn Fn(&str) -> String + Send + Sync>;

pub struct Chart {
    options: ChartOptions,
    /// `set_line_paint`
    line_paint: Option<ColorPaint>,
    /// `set_text_paint`
    text_paint: Option<ColorPaint>,
    measurer: Box<dyn TextMeasurer>,
    width: f64,
    height: f64,
    price_axis_width: f64,
    left_axis_width: f64,
    time_axis_height: f64,
    pending: Vec<TimeScaleOp>,
    crosshair: Option<CrosshairState>,
    /// 游標命中的數列（ChartModel.hoveredSource）
    hovered_source: Option<Source>,
    time_scale: TimeScale,
    price_scale: PriceScale,
    /// 成交量用的疊加價格軸
    volume_scale: PriceScale,
    /// 左側價格軸（LineOptions／HistogramOptions.left_scale 的數列）
    left_scale: PriceScale,
    bars: Vec<Bar>,
    histograms: Vec<Histogram>,
    lines: Vec<Line>,
    price_lines: Vec<PriceLine>,
    pill_keepout: Vec<[f64; 4]>,
    /// 移進圖區的膠囊上次的右緣（標題 → x）：拖動時原位還空著就不動，不會一直跳
    pill_spots: std::cell::RefCell<std::collections::HashMap<String, f64>>,
    axis_pills: Vec<AxisPill>,
    left_axis_pills: Vec<AxisPill>,
    pane_pills: Vec<AxisPill>,
    /// `set_pane_pill_column`
    pane_pill_column: f64,
    /// 右緣基準固定是時間軸最後一點（`set_base_at_last_time`）
    base_at_last_time: bool,
    markers: Vec<SeriesMarker>,
    drawings: Vec<Drawing>,
    volume_profile: Option<VolumeProfile>,
    rr_zone: Option<RrZone>,
    rr_labels: RrLabels,
    time_marks: Vec<TimeMark>,
    trade_line_keepout: Vec<(f64, f64, f64, f64)>,
    value_area: Option<ValueArea>,
    vp_left: bool,
    vp_width_ratio: Option<f64>,
    vp_dim_outside: bool,
    vp_delta: bool,
    vp_reserve: bool,
    /// 右邊讓給量價分布的寬（K 棒畫到它左邊為止）；多窗格時副圖跟主圖一樣，由 stack 填
    pub(crate) right_reserve: Option<f64>,
    watermark: (String, String),
    watermark_scale: f64,
    trade_lines: Vec<TradeLine>,
    trade_line_styles: Vec<TradeLineStyle>,
    axis_plus: Option<(f64, String)>,
    trade_surface: String,
    autoscale_prices: Vec<f64>,
    bands: Vec<Band>,
    time_bands: Vec<TimeBand>,
    /// 色帶頂上的字（照索引對 time_bands；回撤多深）
    time_band_labels: Vec<String>,
    pane_width: f64,
    pane_height: f64,
    /// 自訂名字的疊加價格軸（set_lines／set_histograms 時照數列重建）
    overlays: Vec<(String, PriceScale)>,
    /// 上一次雙指縮放的累計倍率（PaneWidget._prevPinchScale）
    prev_pinch_scale: f64,
}

impl Chart {
    /// `measurer` 由畫圖層提供（用它實際的字型量字）。width／height 是整張圖（含兩軸）。
    /// 跟 createChart 一樣：第一次版面配置時價格軸還沒有資料，寬度是 0。
    pub fn new(
        options: ChartOptions,
        measurer: Box<dyn TextMeasurer>,
        width: f64,
        height: f64,
    ) -> Self {
        let time_scale = TimeScale::new(
            options.time_scale.clone(),
            options.font_size,
            options.locale,
        );
        let price_scale = PriceScale::new(options.right_price_scale.clone(), options.font_size);
        // overlayPriceScales 的預設（= priceScaleOptionsDefaults）＋成交量的 scaleMargins
        let mut vo = PriceScaleOptions::default();
        if let Some(v) = &options.volume {
            vo.scale_margins_top = v.scale_margin_top;
            vo.scale_margins_bottom = v.scale_margin_bottom;
        }
        let volume_scale = PriceScale::new(vo, options.font_size);
        let left_scale = PriceScale::new(options.left_price_scale.clone(), options.font_size);
        let mut c = Self {
            options,
            line_paint: None,
            text_paint: None,
            measurer,
            width: suggest_chart_size(width),
            height: suggest_chart_size(height),
            price_axis_width: 0.0,
            left_axis_width: 0.0,
            time_axis_height: 0.0,
            pending: Vec::new(),
            crosshair: None,
            hovered_source: None,
            time_scale,
            price_scale,
            volume_scale,
            left_scale,
            bars: Vec::new(),
            histograms: Vec::new(),
            lines: Vec::new(),
            price_lines: Vec::new(),
            pill_keepout: Vec::new(),
            pill_spots: Default::default(),
            axis_pills: Vec::new(),
            left_axis_pills: Vec::new(),
            pane_pills: Vec::new(),
            pane_pill_column: 0.0,
            base_at_last_time: false,
            markers: Vec::new(),
            drawings: Vec::new(),
            volume_profile: None,
            rr_zone: None,
            rr_labels: RrLabels::default(),
            time_marks: Vec::new(),
            trade_line_keepout: Vec::new(),
            value_area: None,
            vp_left: false,
            vp_width_ratio: None,
            vp_dim_outside: false,
            vp_delta: false,
            vp_reserve: false,
            right_reserve: None,
            watermark: (String::new(), String::new()),
            watermark_scale: 1.0,
            trade_lines: Vec::new(),
            trade_line_styles: Vec::new(),
            axis_plus: None,
            trade_surface: String::new(),
            autoscale_prices: Vec::new(),
            bands: Vec::new(),
            time_bands: Vec::new(),
            time_band_labels: Vec::new(),
            pane_width: 0.0,
            pane_height: 0.0,
            prev_pinch_scale: 0.0,
            overlays: Vec::new(),
        };
        c.apply_layout(0.0, 0.0);
        c
    }

    /// 整張圖改大小（下一個 frame 重排）。跟 lightweight-charts 一樣先取成偶數（suggestChartSize）
    pub fn resize(&mut self, width: f64, height: f64) {
        self.set_size(suggest_chart_size(width), suggest_chart_size(height));
    }

    /// 不取偶數（ChartStack 分給各 pane 的大小）
    pub(crate) fn set_size(&mut self, width: f64, height: f64) {
        self.width = width;
        self.height = height;
    }

    pub fn scroll_to_position(&mut self, position: f64) {
        self.pending.push(TimeScaleOp::RightOffset(position));
    }
    pub fn set_bar_spacing(&mut self, v: f64) {
        self.pending.push(TimeScaleOp::BarSpacing(v));
    }
    pub fn fit_content(&mut self) {
        self.pending.push(TimeScaleOp::FitContent);
    }
    pub fn set_visible_logical_range(&mut self, from: f64, to: f64) {
        self.pending.push(TimeScaleOp::ApplyRange(from, to));
    }
    /// 依時間設可見範圍（網站的 1M、6M… 按鈕；TimeScaleApi.setVisibleRange）。
    /// 跟 lightweight-charts 一樣：呼叫當下就換成第幾根，下一個 frame 套用。
    pub fn set_visible_time_range(&mut self, from: HorzTime, to: HorzTime) {
        if let (Some(a), Some(b)) = (
            self.time_scale.time_to_index(from, true),
            self.time_scale.time_to_index(to, true),
        ) {
            self.pending
                .push(TimeScaleOp::ApplyRange(a as f64, b as f64));
        }
    }

    pub fn reset_time_scale(&mut self) {
        self.pending.push(TimeScaleOp::Reset);
    }

    pub fn layout(&self) -> Layout {
        Layout {
            pane_width: self.pane_width,
            pane_height: self.pane_height,
            price_axis_width: self.price_axis_width,
            time_axis_height: self.time_axis_height,
            left_axis_width: self.left_axis_width,
        }
    }

    /// TimeAxisWidget.optimalHeight＋suggestTimeScaleHeight（不畫時間軸時是 0）
    pub(crate) fn time_axis_optimal_height(&self) -> f64 {
        if !self.time_scale.options().visible {
            return 0.0;
        }
        let fs = self.options.font_size;
        let h = (1.0 + 5.0 + fs + 3.0 * fs / 12.0 * 2.0 + 4.0 * fs / 12.0).ceil();
        h + h % 2.0
    }

    /// PriceAxisWidget.optimalWidth（含 suggestPriceScaleWidth）。
    /// 跟 lightweight-charts 的差別：它在價格軸變窄時要等下一次 full update 才縮，這裡每個 frame 都照最適寬度。
    pub(crate) fn price_axis_optimal_width(&mut self) -> f64 {
        self.axis_optimal_width(false)
    }

    /// 左軸的寬：沒開是 0，開了照 minimumWidth 和偶數（同右軸）
    pub(crate) fn left_axis_optimal_width(&mut self) -> f64 {
        if !self.left_scale.options().visible {
            return 0.0;
        }
        let w = self
            .axis_optimal_width(true)
            .max(self.left_scale.options().minimum_width);
        w + w % 2.0
    }

    fn axis_optimal_width(&mut self, left: bool) -> f64 {
        self.recalculate_price_scale();
        let o = self.renderer_options();
        let m = self.measurer.as_ref();
        let scale = self.axis_scale(left);
        let marks = scale.marks();
        let mut max_w: f64 = measure_text(m, &scale.options().unit, &o.font);
        if let (Some(a), Some(b)) = (marks.first(), marks.last()) {
            max_w = max_w
                .max(measure_text(m, &a.label, &o.font))
                .max(measure_text(m, &b.label, &o.font));
        }
        if let Some(l) = self.last_value_label().filter(|_| !left) {
            max_w = max_w.max(measure_text(m, &l.text, &o.font));
        }
        for (_, l, _) in self
            .price_line_labels()
            .into_iter()
            .filter(|(s, _, _)| self.on_left_scale(*s) == left)
        {
            max_w = max_w.max(measure_text(m, &l.text, &o.font));
        }
        // 直方圖、線的最新值標籤（lastValueVisible 關掉時沒有字）
        let series = (0..self.histograms.len())
            .map(Source::Histogram)
            .chain((0..self.lines.len()).map(Source::Line))
            .filter(|&s| self.on_left_scale(s) == left);
        for (l, _) in series.filter_map(|s| self.series_last_value_label(s)) {
            if l.visible {
                max_w = max_w.max(measure_text(m, &l.text, &o.font));
            }
        }
        // priceScaleCrosshairLabelVisible：十字線的價格標籤有顯示才算它可能的寬度
        let ch = &self.options.crosshair;
        let crosshair_label_visible =
            ch.mode != CrosshairMode::Hidden && ch.horz_line.visible && ch.horz_line.label_visible;
        if let (Some(first_value), true) = (scale.first_value(), crosshair_label_visible) {
            // 十字線的價格標籤可能出現的最寬文字
            let top = scale.coordinate_to_price(1.0, first_value);
            let bottom = scale.coordinate_to_price(self.pane_height - 2.0, first_value);
            let a = scale.format_price(top.min(bottom).floor() + 0.11111111111111, first_value);
            let b = scale.format_price(top.max(bottom).ceil() - 0.11111111111111, first_value);
            max_w = max_w
                .max(measure_text(m, &a, &o.font))
                .max(measure_text(m, &b, &o.font));
        }
        let w = if max_w == 0.0 { 34.0 } else { max_w };
        let res =
            (o.border_size + o.tick_length + o.padding_inner + o.padding_outer + 5.0 + w).ceil();
        res + res % 2.0
    }

    /// ChartWidget._adjustSizeImpl（一個圖區、右價格軸，可能有左價格軸）
    pub(crate) fn apply_layout(&mut self, price_axis_width: f64, left_axis_width: f64) {
        let paw = price_axis_width.max(self.price_scale.options().minimum_width);
        let paw = paw + paw % 2.0;
        let pane_width = (self.width - paw - left_axis_width).max(0.0);
        let tah = self.time_axis_optimal_height();
        let pane_height = if self.height < tah {
            0.0
        } else {
            self.height - tah
        }
        .max(2.0);
        self.price_axis_width = paw;
        self.left_axis_width = left_axis_width;
        self.time_axis_height = tah;
        self.pane_height = pane_height;
        self.price_scale.set_height(pane_height);
        self.volume_scale.set_height(pane_height);
        for (_, sc) in &mut self.overlays {
            sc.set_height(pane_height);
        }
        self.left_scale.set_height(pane_height);
        self.pane_width = pane_width;
        let reserve = self
            .right_reserve
            .unwrap_or_else(|| self.vp_reserve_width())
            .max(self.pane_pill_column);
        self.time_scale.set_width(if reserve < pane_width {
            pane_width - reserve
        } else {
            pane_width
        });
    }

    /// 量價分布在右邊、而且要讓位時，它佔的寬；不然 0
    pub(crate) fn vp_reserve_width(&self) -> f64 {
        if self.vp_reserve && !self.vp_left && self.shown_volume_profile().is_some() {
            volume_profile::histogram_width_with(
                self.width - self.left_axis_width,
                self.pane_width,
                self.vp_width_ratio,
            )
        } else {
            0.0
        }
    }

    /// 畫一個 frame：重排版面、套用排隊的時間軸操作、畫圖區和兩軸。
    pub fn render(&mut self) -> Frame {
        self.settle_layout();
        self.apply_pending();
        self.settle_layout();
        self.draw()
    }

    /// 套用排隊的時間軸操作（fit_content、set_visible_logical_range…）
    pub(crate) fn apply_pending(&mut self) {
        for op in std::mem::take(&mut self.pending) {
            match op {
                TimeScaleOp::FitContent => self.time_scale.fit_content(),
                TimeScaleOp::ApplyRange(a, b) => self.time_scale.set_logical_range(a, b),
                TimeScaleOp::BarSpacing(v) => self.time_scale.set_bar_spacing(v),
                TimeScaleOp::RightOffset(v) => self.time_scale.set_right_offset(v),
                TimeScaleOp::Reset => self.time_scale.restore_default(),
            }
        }
    }

    /// 照現在的版面畫（不重排）
    pub(crate) fn draw(&mut self) -> Frame {
        let pane = self.render_pane();
        let price_axis = self.render_price_axis(false);
        let left_axis = self.render_price_axis(true);
        let time_axis = self.render_time_axis(self.time_axis_height);
        let pane_top = self.render_pane_top();
        let price_axis_top = self.render_price_axis_top(false);
        let left_axis_top = self.render_price_axis_top(true);
        let time_axis_top = self.render_time_axis_top();
        let overlay = self.render_overlay();
        Frame {
            layout: self.layout(),
            pane,
            price_axis,
            time_axis,
            pane_top,
            price_axis_top,
            time_axis_top,
            left_axis,
            left_axis_top,
            overlay,
        }
    }

    /// 價格軸寬會影響時間軸寬→可見範圍→價格範圍→刻度文字→價格軸寬，重算到穩定
    /// （lightweight-charts 要等後面幾個 frame 才穩；這裡同一個 frame 就穩，畫面不會閃）。
    fn settle_layout(&mut self) {
        // 先照現在的寬套一次：只改高（寬不變）時下面的迴圈會直接跳出，圖區高度會停在舊的
        self.apply_layout(self.price_axis_width, self.left_axis_width);
        for _ in 0..4 {
            let w = self.price_axis_optimal_width();
            let lw = self.left_axis_optimal_width();
            if w == self.price_axis_width
                && lw == self.left_axis_width
                && self.pane_width == (self.width - w - lw).max(0.0)
            {
                break;
            }
            self.apply_layout(w, lw);
        }
    }

    // ── 滑鼠操作（照 ChartWidget／PaneWidget／PriceAxisWidget／TimeAxisWidget 的處理）──
    // 都是立刻改狀態，之後呼叫 render()。座標是 CSS 像素：x 從圖的左邊算（就是圖區左邊），
    // y 從圖區上面算。

    /// 滾輪（WheelEvent，deltaMode 像素）：上下滾以 x 為中心縮放時間軸，左右滾捲動。
    pub fn wheel(&mut self, x: f64, delta_x: f64, delta_y: f64) {
        let dx = delta_x / 100.0;
        let dy = -(delta_y / 100.0);
        if dy != 0.0 {
            let scale = dy.signum() * dy.abs().min(1.0);
            self.time_scale.zoom_time(x, scale);
        }
        if dx != 0.0 {
            // ChartModel.scrollChart；80 是 lightweight-charts 的係數，負號是「自然」方向
            self.time_scale.start_scroll(0.0);
            self.time_scale.scroll_to(dx * -80.0);
            self.time_scale.end_scroll();
        }
    }

    /// 雙指縮放開始（PaneWidget.pinchStartEvent）
    pub fn pinch_start(&mut self) {
        self.prev_pinch_scale = 1.0;
    }

    /// 雙指縮放（PaneWidget.pinchEvent）：x 是兩指中點（圖區座標），scale 是從開始算的累計倍率（現在兩指距離／開始時）
    pub fn pinch(&mut self, x: f64, scale: f64) {
        let zoom = (scale - self.prev_pinch_scale) * 5.0;
        self.prev_pinch_scale = scale;
        self.time_scale.zoom_time(x, zoom);
    }

    /// 按住拖曳圖區：時間軸跟著捲；價格軸不是自動縮放時，價格也跟著上下捲。
    pub fn pane_drag_start(&mut self, x: f64, y: f64) {
        if self.time_scale.is_empty() {
            return;
        }
        if !self.price_scale.is_empty() {
            self.price_scale.start_scroll(y);
        }
        self.time_scale.start_scroll(x);
    }
    pub fn pane_drag_move(&mut self, x: f64, y: f64) {
        if !self.price_scale.is_empty() {
            self.price_scale.scroll_to(y);
        }
        self.time_scale.scroll_to(x);
    }
    pub fn pane_drag_end(&mut self) {
        self.time_scale.end_scroll();
        self.price_scale.end_scroll();
    }

    /// 按住拖曳價格軸：上下縮放價格（會關掉自動縮放）。y 從圖區上面算。
    pub fn price_axis_drag_start(&mut self, y: f64) {
        self.price_scale.start_scale(y);
    }
    pub fn price_axis_drag_move(&mut self, y: f64) {
        self.price_scale.scale_to(y);
    }
    pub fn price_axis_drag_end(&mut self) {
        self.price_scale.end_scale();
    }
    /// 雙擊價格軸：回到自動縮放（Pane.resetPriceScale）
    pub fn reset_price_scale(&mut self) {
        self.price_scale.set_auto_scale(true);
        self.recalculate_price_scale();
    }

    /// 左軸的拖曳縮放、雙擊（同右軸那組）
    pub fn left_axis_drag_start(&mut self, y: f64) {
        self.left_scale.start_scale(y);
    }
    pub fn left_axis_drag_move(&mut self, y: f64) {
        self.left_scale.scale_to(y);
    }
    pub fn left_axis_drag_end(&mut self) {
        self.left_scale.end_scale();
    }
    pub fn reset_left_price_scale(&mut self) {
        self.left_scale.set_auto_scale(true);
        self.recalculate_price_scale();
    }

    /// 按住拖曳時間軸：左右縮放（K 棒變寬變窄）。x 從圖區左邊算。
    pub fn time_axis_drag_start(&mut self, x: f64) {
        self.time_scale.start_scale(x);
    }
    pub fn time_axis_drag_move(&mut self, x: f64) {
        self.time_scale.scale_to(x);
    }
    pub fn time_axis_drag_end(&mut self) {
        self.time_scale.end_scale();
    }

    /// 只有十字線動（滑鼠移動）時用：只重算三個上層，主層沿用上一個 frame
    /// （lightweight-charts 的 InvalidationLevel.Cursor）。版面、捲動、資料有變就要用 render()。
    pub fn render_cursor(&self) -> CursorFrame {
        CursorFrame {
            pane_top: self.render_pane_top(),
            price_axis_top: self.render_price_axis_top(false),
            time_axis_top: self.render_time_axis_top(),
            left_axis_top: self.render_price_axis_top(true),
        }
    }

    /// 建好之後切十字線模式（App 的「完整／磁吸／隱藏」）；正在顯示的十字線等下一次移動才照新模式吸附。
    /// 隱藏時價格軸不再預留十字線標籤的寬度，要 `render()` 重排
    pub fn set_crosshair_mode(&mut self, mode: CrosshairMode) {
        self.options.crosshair.mode = mode;
    }

    /// 多張圖上下排時，讓價格軸等寬：讀每張的 `layout().price_axis_width`，取最大的設給每一張
    /// （網站的作法：rightPriceScale.minimumWidth）。下一個 frame 生效。
    pub fn set_price_axis_min_width(&mut self, w: f64) {
        self.price_scale.set_minimum_width(w);
    }

    /// 同 `set_price_axis_min_width`，左軸
    pub fn set_left_axis_min_width(&mut self, w: f64) {
        self.left_scale.set_minimum_width(w);
    }

    /// 那一邊的價格軸要多寬才放得下每顆膠囊的標題和數字（`PillValue::Line` 取畫面最右邊那根的值）；沒有膠囊是 0。
    /// 給 App 決定軸寬用，這裡不會自己撐寬
    pub fn pills_axis_width(&mut self, left: bool) -> f64 {
        self.recalculate_price_scale();
        let src = if left {
            &self.left_axis_pills
        } else {
            &self.axis_pills
        };
        self.position_pills(src, left)
            .iter()
            .map(|p| {
                axis_pills::pill_width_sized(
                    &p.label,
                    &p.text,
                    p.emphasis,
                    self.options.pill_font_size,
                    self.measurer.as_ref(),
                ) + axis_pills::RIGHT_INSET
                    + if p.emphasis { 1.0 } else { 0.0 }
            })
            .fold(0.0, f64::max)
    }

    /// 左右價格軸的資料上緣至少離圖區頂幾 px（App 副圖左上角的資訊列高；比 scale_margins_top 大才有作用）。
    /// 截頂的小段和數字也從那裡算起
    pub fn set_min_top_px(&mut self, px: f64) {
        self.price_scale.set_min_top_px(px);
        self.left_scale.set_min_top_px(px);
    }

    /// App 疊在圖區上的東西（圖例、按鈕）佔的框 [左, 上, 右, 下]（圖區座標）：移進圖區的膠囊、
    /// 截頂的數字、標記的字（marker_text_spread）不放到底下
    pub fn set_pill_keepout(&mut self, boxes: Vec<[f64; 4]>) {
        self.pill_keepout = boxes;
    }

    /// 別張圖的滑鼠移到某個時間時，這張在同一個時間顯示十字線
    /// （IChartApi.setCrosshairPosition(NaN, time, series) → setAndSaveSyntheticPosition）。
    /// 不判斷游標命中（skipEvent）。Magnet 模式會吸到第一個數列在那根的值。
    pub fn set_crosshair_time(&mut self, time: HorzTime) {
        self.recalculate_price_scale();
        let Some(index) = self.time_scale.time_to_index(time, true) else {
            return;
        };
        if self.price_scale.first_value().is_none() {
            return;
        }
        let x = self.time_scale.index_to_coordinate(index);
        self.set_crosshair_impl(x, f64::NAN);
    }

    /// 滑鼠移到圖區 (x, y)（ChartModel.setAndSaveCurrentPosition）。用上一個 frame 的版面算。
    pub fn set_crosshair_position(&mut self, x: f64, y: f64) {
        self.set_crosshair_impl(x, y);
        // ChartModel.setAndSaveCurrentPosition → hitTestPane：用滑鼠原始位置（不是吸附後的）
        self.hovered_source = self.hit_test(x, y);
    }

    fn set_crosshair_impl(&mut self, x: f64, y: f64) {
        self.recalculate_price_scale();
        let mut index = self.time_scale.coordinate_to_index(x);
        if let Some((l, r)) = self.time_scale.visible_strict_range() {
            index = index.max(l).min(r);
        }
        let first_value = self.price_scale.first_value();
        let mut price = match first_value {
            Some(fv) => self.price_scale.coordinate_to_price(y, fv),
            None => f64::NAN,
        };
        price = self.magnet_align(price, index);
        if first_value.is_none() || self.price_scale.is_empty() {
            price = f64::NAN;
        }
        self.crosshair = Some(CrosshairState { index, price });
    }

    /// 游標命中的數列（hitTestPane）：從最上面的數列往下，各數列取最好的命中，再比 isBetterHit
    pub fn hit_test(&mut self, x: f64, y: f64) -> Option<Source> {
        let first = self.first_bar()?;
        if self.options.volume.is_some() && self.has_candles() {
            self.recalculate_volume_scale();
        }
        let bs = self.time_scale.bar_spacing();
        const TOLERANCE: f64 = 3.0; // seriesOptionsDefaults.hitTestTolerance
        let mut best: Option<(Source, crate::hit_test::Candidate)> = None;
        for src in self.sources().into_iter().rev() {
            let cand = match src {
                Source::Candles => {
                    let (items, from) = self.candle_items(first);
                    let range: Vec<(i64, f64, f64, f64)> = items
                        .iter()
                        .enumerate()
                        .map(|(k, it)| ((from + k) as i64, it.x, it.high_y, it.low_y))
                        .collect();
                    let body = crate::hit_test::series_range(&range, x, y, bs, TOLERANCE);
                    let line = self.price_line(first).and_then(|(ly, _)| {
                        crate::hit_test::horizontal_line(
                            ly,
                            y,
                            self.options.candlestick.price_line_width,
                        )
                    });
                    // K 棒範圍、最新價線、價格線，取最好的那個
                    let price_lines = self.price_line_hits(src, y);
                    body.into_iter()
                        .chain(line)
                        .chain(price_lines)
                        .fold(None, |best, c| {
                            if crate::hit_test::is_better_hit(&c, best.as_ref()) {
                                Some(c)
                            } else {
                                best
                            }
                        })
                }
                Source::Histogram(hi) => {
                    let (items, base) = self.histogram_items(hi);
                    let range: Vec<(i64, f64, f64, f64)> =
                        items.iter().map(|it| (it.time, it.x, it.y, base)).collect();
                    crate::hit_test::series_range(&range, x, y, bs, TOLERANCE)
                }
                Source::Volume => {
                    let items = self.volume_items(first);
                    let base = self
                        .volume_scale
                        .price_to_coordinate(0.0, self.bars[first].volume);
                    let range: Vec<(i64, f64, f64, f64)> =
                        items.iter().map(|it| (it.time, it.x, it.y, base)).collect();
                    crate::hit_test::series_range(&range, x, y, bs, TOLERANCE)
                }
                Source::Line(li) => {
                    let pts: Vec<(f64, f64)> =
                        self.line_points(li).iter().map(|p| (p.x, p.y)).collect();
                    crate::hit_test::line_series(
                        &pts,
                        x,
                        y,
                        self.lines[li].options.width,
                        self.lines[li].options.points_radius(),
                        bs,
                        TOLERANCE,
                    )
                }
            };
            // 線、直方圖上的價格線（K 棒的上面已經算了）
            let cand = if matches!(src, Source::Histogram(_) | Source::Line(_)) {
                self.price_line_hits(src, y).into_iter().fold(cand, |b, c| {
                    if crate::hit_test::is_better_hit(&c, b.as_ref()) {
                        Some(c)
                    } else {
                        b
                    }
                })
            } else {
                cand
            };
            if let Some(c) = cand {
                if crate::hit_test::is_better_hit(&c, best.as_ref().map(|b| &b.1)) {
                    best = Some((src, c));
                }
            }
        }
        best.map(|b| b.0)
    }

    /// 加入順序（orderedSources）
    fn sources(&self) -> Vec<Source> {
        let mut v = Vec::new();
        if self.has_candles() {
            v.push(Source::Candles);
            if self.options.volume.is_some() {
                v.push(Source::Volume);
            }
        }
        v.extend((0..self.histograms.len()).map(Source::Histogram));
        v.extend((0..self.lines.len()).map(Source::Line));
        v
    }

    /// 畫的順序（orderedSourcesForRendering）：命中的數列移到最後
    fn rendering_order(&self) -> Vec<Source> {
        let mut v = self.sources();
        if let (true, Some(h)) = (self.options.hovered_series_on_top, self.hovered_source) {
            if let Some(i) = v.iter().position(|s| *s == h) {
                let s = v.remove(i);
                v.push(s);
            }
        }
        v
    }

    /// 十字線在圖區的 (x, y)（Crosshair._tryToUpdateData）
    fn crosshair_xy(&self, c: &CrosshairState) -> (f64, f64) {
        let x = if self.time_scale.is_empty() {
            0.0
        } else {
            self.time_scale.index_to_coordinate(c.index)
        };
        let y = match self.price_scale.first_value() {
            Some(fv) if !self.price_scale.is_empty() && !c.price.is_nan() => {
                self.price_scale.price_to_coordinate(c.price, fv)
            }
            _ => f64::NAN,
        };
        (x, y)
    }

    /// 十字線所在那根；沒有十字線或游標在時間軸外（沒有時間點）時是 None
    pub fn hovered(&self) -> Option<Hovered> {
        let c = self.crosshair?;
        let time = self.time_scale.index_to_time(c.index)?;
        let bar = usize::try_from(c.index)
            .ok()
            .and_then(|i| self.bars.get(i))
            .copied();
        Some(Hovered {
            index: c.index,
            time,
            bar,
            lines: (0..self.lines.len())
                .map(|li| self.line_value(li, c.index))
                .collect(),
        })
    }

    /// 滑鼠離開圖區
    pub fn clear_crosshair(&mut self) {
        self.crosshair = None;
        self.hovered_source = None;
    }

    /// Magnet.align
    fn magnet_align(&self, price: f64, index: i64) -> f64 {
        let mode = self.options.crosshair.mode;
        if mode == CrosshairMode::Normal {
            return price;
        }
        let Some(fv) = self.price_scale.first_value() else {
            return price;
        };
        let y = self.price_scale.price_to_coordinate(price, fv);
        if self.price_scale.is_empty() {
            return price;
        }
        // 左右價格軸上每個數列在這根的值（各用自己的軸換 y），依加入順序：K 棒的開高低收（或收），直方圖和線的值（就是它們的 Close）
        let mut cands: Vec<f64> = Vec::new();
        if let Some(b) = usize::try_from(index).ok().and_then(|i| self.bars.get(i)) {
            let values: Vec<f64> = if mode == CrosshairMode::MagnetOhlc {
                vec![b.open, b.high, b.low, b.close]
            } else {
                vec![b.close]
            };
            cands.extend(
                values
                    .iter()
                    .map(|v| self.price_scale.price_to_coordinate(*v, fv)),
            );
        }
        // 疊加價格軸（成交量軸上的線）不算（pane.isOverlay）
        let value_sources: Vec<Source> = (0..self.histograms.len())
            .map(Source::Histogram)
            .chain((0..self.lines.len()).map(Source::Line))
            .filter(|&s| !self.on_overlay(s))
            .collect();
        for s in value_sources {
            if let (Some(v), Some((sfv, _)), Some(sc)) = (
                self.value_at(s, index),
                self.first_value_of(s),
                self.scale_of(s),
            ) {
                if !sc.is_empty() {
                    cands.push(sc.price_to_coordinate(v, sfv));
                }
            }
        }
        if cands.is_empty() {
            return price;
        }
        cands.sort_by(|a, b| {
            (a - y)
                .abs()
                .partial_cmp(&(b - y).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        self.price_scale.coordinate_to_price(cands[0], fv)
    }

    /// 圖區上層：十字線（CrosshairRenderer）
    /// 圖區上層：十字線、線上的圓點，再畫價格線標題
    fn render_pane_top(&self) -> Vec<Prim> {
        let scope = self.scope();
        let mut ctx = Canvas::default();
        ctx.clear_rect(0.0, 0.0, scope.bitmap_width, scope.bitmap_height);
        self.draw_crosshair(&mut ctx, &scope);
        self.draw_pane_labels(&mut ctx, &scope);
        ctx.prims
    }

    fn draw_crosshair(&self, ctx: &mut Canvas, scope: &Scope) {
        let o = &self.options.crosshair;
        let Some(c) = self.crosshair else {
            return;
        };
        if o.mode == CrosshairMode::Hidden || (!o.vert_line.visible && !o.horz_line.visible) {
            return;
        }
        let (cx, cy) = self.crosshair_xy(&c);
        let x = crate::helpers::js::round(cx * scope.horizontal_pixel_ratio);
        let y = crate::helpers::js::round(cy * scope.vertical_pixel_ratio);
        ctx.save();
        ctx.set_line_cap(crate::render::LineCap::Butt);
        if o.vert_line.visible && x >= 0.0 {
            ctx.set_line_width((o.vert_line.width * scope.horizontal_pixel_ratio).floor());
            ctx.set_stroke_style(&o.vert_line.color);
            ctx.set_line_style(o.vert_line.style);
            ctx.draw_vertical_line(x, 0.0, scope.bitmap_height);
        }
        if o.horz_line.visible && y >= 0.0 {
            ctx.set_line_width((o.horz_line.width * scope.vertical_pixel_ratio).floor());
            ctx.set_stroke_style(&o.horz_line.color);
            ctx.set_line_style(o.horz_line.style);
            ctx.draw_horizontal_line(y, 0.0, scope.bitmap_width);
        }
        ctx.restore();
        // CrosshairMarksPaneView：線上的圓點
        if o.mode != CrosshairMode::Hidden {
            for li in 0..self.lines.len() {
                let lo = &self.lines[li].options;
                let (Some(v), Some((lfv, _)), Some(scale)) = (
                    self.line_value(li, c.index),
                    self.line_first_value(li),
                    self.scale_of(Source::Line(li)),
                ) else {
                    continue;
                };
                if !lo.crosshair_marker_visible {
                    continue;
                }
                let line_color = if lo.crosshair_marker_background_color.is_empty() {
                    lo.bar_color(v)
                } else {
                    &lo.crosshair_marker_background_color
                };
                let line_color = &self.paint(line_color);
                let back_color = if lo.crosshair_marker_border_color.is_empty() {
                    &self.options.background
                } else {
                    &lo.crosshair_marker_border_color
                };
                marks::draw(
                    ctx,
                    scope,
                    &MarkData {
                        x: self.time_scale.index_to_coordinate(c.index),
                        y: scale.price_to_coordinate(v, lfv),
                        line_color,
                        back_color,
                        radius: lo.crosshair_marker_radius,
                        line_width: lo.crosshair_marker_border_width,
                    },
                );
            }
        }
    }

    /// 價格軸上層：十字線的價格標籤（CrosshairPriceAxisView）。左軸的價格由 y 換（不是預設的價格軸）
    fn render_price_axis_top(&self, left: bool) -> Vec<Prim> {
        let width = self.axis_width(left);
        if left && width == 0.0 {
            return Vec::new();
        }
        let scope = self.scope_for(width, self.pane_height);
        let mut ctx = Canvas::default();
        ctx.clear_rect(0.0, 0.0, scope.bitmap_width, scope.bitmap_height);
        let o = &self.options.crosshair;
        let scale = self.axis_scale(left);
        let (Some(c), Some(fv)) = (self.crosshair, scale.first_value()) else {
            return ctx.prims;
        };
        // 價格是 NaN：十字線在別的 pane（ChartStack），這裡只有直線
        if o.mode == CrosshairMode::Hidden
            || !o.horz_line.label_visible
            || scale.is_empty()
            || c.price.is_nan()
        {
            return ctx.prims;
        }
        let y = self.crosshair_xy(&c).1;
        let price = if left {
            scale.coordinate_to_price(y, fv)
        } else {
            c.price
        };
        let (background, foreground) = contrast_colors(&o.horz_line.label_background_color);
        let pad = 2.0 / 12.0 * self.options.font_size;
        let label = LabelData {
            text: scale.format_price(price, fv),
            visible: true,
            tick_visible: scale.options().ticks_visible,
            move_text_to_invisible_tick: false,
            color: foreground,
            border_visible: false,
            separator_visible: false,
            background,
            coordinate: y,
            render_coordinate: None,
            fixed_coordinate: None,
            additional_padding_top: pad,
            additional_padding_bottom: pad,
        };
        let ro = self.renderer_options();
        self.cover_pills_under(
            &mut ctx,
            &scope,
            left,
            y,
            label.height(&ro),
            &label.background,
        );
        price_axis_view::draw(
            &mut ctx,
            &scope,
            width,
            &ro,
            self.measurer.as_ref(),
            &label,
            axis_label_align(left),
        );
        ctx.prims
    }

    /// 十字線價格框比膠囊窄，只蓋掉膠囊的一半（名字第一個字不見）：框碰到膠囊時，先用框的底色鋪滿整條軸寬、
    /// 上下蓋住那顆。用框的底色是因為 App 的圖底是透明的（底色由元件畫在後面），拿圖底色蓋等於沒蓋
    fn cover_pills_under(
        &self,
        ctx: &mut Canvas,
        scope: &Scope,
        left: bool,
        y: f64,
        height: f64,
        color: &str,
    ) {
        // 現價那顆外面多 1px 白框
        let half = axis_pills::PILL_H / 2.0 + 1.0;
        let (mut top, mut bottom) = (y - height / 2.0, y + height / 2.0);
        let mut touched = false;
        for p in self.placed_pills(left) {
            if (p.y - y).abs() < half + height / 2.0 {
                touched = true;
                top = top.min(p.y - half);
                bottom = bottom.max(p.y + half);
            }
        }
        if touched {
            let top = (top * scope.vertical_pixel_ratio).floor();
            let bottom = (bottom * scope.vertical_pixel_ratio).ceil();
            ctx.set_fill_style(color);
            ctx.fill_rect(0.0, top, scope.bitmap_width, bottom - top);
        }
    }

    /// 時間軸上層：十字線的時間標籤（CrosshairTimeAxisView＋TimeAxisViewRenderer）
    fn render_time_axis_top(&self) -> Vec<Prim> {
        if self.time_axis_height == 0.0 {
            return Vec::new();
        }
        let scope = self.scope_for(self.pane_width, self.time_axis_height);
        let mut ctx = Canvas::default();
        ctx.clear_rect(0.0, 0.0, scope.bitmap_width, scope.bitmap_height);
        let o = &self.options.crosshair;
        let Some(c) = self.crosshair else {
            return ctx.prims;
        };
        if o.mode == CrosshairMode::Hidden
            || !o.vert_line.label_visible
            || self.time_scale.is_empty()
        {
            return ctx.prims;
        }
        let Some(time) = self.time_scale.index_to_time(c.index) else {
            return ctx.prims;
        };
        let (cx, _) = self.crosshair_xy(&c);
        if !cx.is_finite() {
            return ctx.prims;
        }
        let ts_opts = self.time_scale.options();
        let text = match &self.options.time_formatter {
            Some(f) => (f.0)(&time),
            None => crate::formatters::date::format_horz_item(
                time.timestamp(),
                &self.options.date_format,
                self.options.locale,
                ts_opts.time_visible,
                ts_opts.seconds_visible,
            ),
        };
        let (background, color) = contrast_colors(&o.vert_line.label_background_color);
        let fs = self.options.font_size;
        let font = make_font(fs, &self.options.font_family, None);
        let text_width = crate::helpers::js::round(crate::render::text::measure_text_1_9(
            self.measurer.as_ref(),
            &text,
            &font,
        ));
        if text_width <= 0.0 {
            return ctx.prims;
        }
        let (border, tick_len, pad_top, pad_bottom, horz_margin) =
            (1.0, 5.0, 3.0 * fs / 12.0, 3.0 * fs / 12.0, 9.0 * fs / 12.0);
        let label_width = text_width + 2.0 * horz_margin;
        let half = label_width / 2.0;
        let ts_width = self.time_scale.width();
        let mut coordinate = cx;
        let mut x1 = (coordinate - half).floor() + 0.5;
        if x1 < 0.0 {
            coordinate += (0.0 - x1).abs();
            x1 = (coordinate - half).floor() + 0.5;
        } else if x1 + label_width > ts_width {
            coordinate -= (ts_width - (x1 + label_width)).abs();
            x1 = (coordinate - half).floor() + 0.5;
        }
        let x2 = x1 + label_width;
        let y1 = 0.0;
        let y2 = (y1 + border + tick_len + pad_top + fs + pad_bottom).ceil();
        let (hpr, vpr) = (scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
        let round = crate::helpers::js::round;
        let (x1s, y1s, x2s, y2s, r) = (
            round(x1 * hpr),
            round(y1 * vpr),
            round(x2 * hpr),
            round(y2 * vpr),
            round(2.0 * hpr),
        );
        ctx.save();
        ctx.set_fill_style(&background);
        ctx.begin_path();
        ctx.move_to(x1s, y1s);
        ctx.line_to(x1s, y2s - r);
        ctx.arc_to(x1s, y2s, x1s + r, y2s, r);
        ctx.line_to(x2s - r, y2s);
        ctx.arc_to(x2s, y2s, x2s, y2s - r, r);
        ctx.line_to(x2s, y1s);
        ctx.fill();
        if ts_opts.ticks_visible {
            let tick_x = round(cx * hpr);
            let tick_bottom = round((y1s + tick_len) * vpr);
            ctx.set_fill_style(&color);
            let tw = 1f64.max(hpr.floor());
            ctx.fill_rect(tick_x - (hpr * 0.5).floor(), y1s, tw, tick_bottom - y1s);
        }
        ctx.restore();
        ctx.save();
        ctx.scale(hpr, vpr);
        let y_text = y1 + border + tick_len + pad_top + fs / 2.0;
        ctx.set_font(&font);
        ctx.set_text_align(TextAlign::Left);
        ctx.set_text_baseline(TextBaseline::Middle);
        ctx.set_fill_style(&color);
        let corr = y_mid_correction(self.measurer.as_ref(), "Apr0", &font);
        ctx.translate(x1 + horz_margin, y_text + corr);
        ctx.fill_text(&text, 0.0, 0.0);
        ctx.restore();
        ctx.prims
    }

    // ── ChartStack（多 pane）用 ──

    /// 時間軸狀態照另一個 pane（共用一個時間軸）；自己畫不畫時間軸不變
    pub(crate) fn copy_time_scale(&mut self, from: &TimeScale) {
        let visible = self.time_scale.options().visible;
        self.time_scale = from.clone();
        self.time_scale.set_visible(visible);
    }

    pub(crate) fn set_time_axis_visible(&mut self, visible: bool) {
        self.time_scale.set_visible(visible);
    }

    /// 十字線在別的 pane：這裡只畫直線和線上的圓點（價格 NaN，不畫橫線和價格標籤）
    pub(crate) fn set_crosshair_index(&mut self, index: i64) {
        self.crosshair = Some(CrosshairState {
            index,
            price: f64::NAN,
        });
        self.hovered_source = None;
    }

    pub(crate) fn pixel_ratio(&self) -> f64 {
        self.options.pixel_ratio
    }

    pub(crate) fn crosshair_index(&self) -> Option<i64> {
        self.crosshair.map(|c| c.index)
    }

    pub fn time_scale(&self) -> &TimeScale {
        &self.time_scale
    }
    pub fn time_scale_mut(&mut self) -> &mut TimeScale {
        &mut self.time_scale
    }
    pub fn price_scale(&self) -> &PriceScale {
        &self.price_scale
    }

    /// series.setData：時間由小到大、不重複。
    pub fn set_data(&mut self, bars: Vec<Bar>) {
        let times: Vec<HorzTime> = bars.iter().map(|b| b.time).collect();
        self.bars = bars;
        self.time_scale.set_series_times(&times);
        self.fit_volume_margin();
    }

    /// series.setData 後面接 whitespace（只有時間）：分時圖先放整天 09:00–13:30，還沒成交的分鐘留白，
    /// 再 `fit_content` 看整天。`after` 要比最後一根晚、由小到大。有留白時不能 `update`（LWC 也丟錯），整份重給。
    pub fn set_data_with_whitespace(&mut self, bars: Vec<Bar>, after: Vec<HorzTime>) {
        let times: Vec<HorzTime> = bars.iter().map(|b| b.time).chain(after).collect();
        let base = bars.len().checked_sub(1).map(|i| i as i64);
        self.bars = bars;
        self.time_scale.set_series_times_with_base(&times, base);
        self.fit_volume_margin();
    }

    /// 沒有 K 棒的圖（副圖）用這個定時間軸；直方圖和線逐根對齊這些時間點。
    /// 多張圖要上下對齊時，給它們一樣的時間點（網站是加一條看不見的線做同一件事）。
    pub fn set_times(&mut self, times: Vec<HorzTime>) {
        self.bars.clear();
        self.time_scale.set_times_without_data(&times);
        self.refresh_base();
    }

    /// 右緣基準改用時間軸最後一點，不管最後幾天有沒有值。多張圖共用同一條日期軸時用：
    /// 資料慢幾天的那張也捲得到同一天（不然貼齊右緣會停在自己最後一個有值的點）。預設關
    pub fn set_base_at_last_time(&mut self, on: bool) {
        self.base_at_last_time = on;
        self.refresh_base();
    }

    /// 基準索引＝各數列最後一個有值的時間點的最大值（DataLayer._getBaseIndex），沒有值就不動
    fn refresh_base(&mut self) {
        let n = self.n_points();
        let mut base: Option<i64> = self.bars.len().checked_sub(1).map(|i| i as i64);
        let value_sources: Vec<Source> = (0..self.histograms.len())
            .map(Source::Histogram)
            .chain((0..self.lines.len()).map(Source::Line))
            .collect();
        for s in value_sources {
            let vals = self.values_of(s);
            if let Some(i) = vals[..vals.len().min(n)].iter().rposition(|v| v.is_some()) {
                base = Some(base.map_or(i as i64, |b| b.max(i as i64)));
            }
        }
        if self.base_at_last_time {
            base = n.checked_sub(1).map(|i| i as i64);
        }
        if base.is_some() {
            self.time_scale.set_base(base);
        }
    }

    /// 換掉所有線（均線等），逐根對齊時間點。畫的順序照這裡的順序，在 K 棒、成交量、直方圖之後。
    /// K 棒上的價格線（全部換掉；空的就是清掉）
    pub fn set_price_lines(&mut self, lines: Vec<PriceLine>) {
        self.price_lines = lines;
    }

    /// 百分比軸上第 `li` 條線換算 % 的起算值（firstValue：畫面上第一個有值的點，捲動會變）。
    /// App 的膠囊、圖例用 `(v − base) / |base| × 100` 換成跟軸一樣的 %；沒有值回 None
    pub fn line_percent_base(&self, li: usize) -> Option<f64> {
        (li < self.lines.len())
            .then(|| self.line_first_value(li))
            .flatten()
            .map(|(v, _)| v)
    }

    /// 數列的價格在圖區的 y（series.priceToCoordinate）；還沒畫過、軸是空的回 None。拖曳把手用
    pub fn series_price_to_y(&self, s: Source, price: f64) -> Option<f64> {
        let fv = self.series_first_value(s)?;
        let scale = self.scale_of(s)?;
        (!self.time_scale.is_empty() && !scale.is_empty())
            .then(|| scale.price_to_coordinate(price, fv))
    }

    /// 圖區 y 換回數列的價格（series.coordinateToPrice），拖價格線時用
    pub fn series_y_to_price(&self, s: Source, y: f64) -> Option<f64> {
        let fv = self.series_first_value(s)?;
        let scale = self.scale_of(s)?;
        (!self.time_scale.is_empty() && !scale.is_empty()).then(|| scale.coordinate_to_price(y, fv))
    }

    /// 游標 y 底下的價格線（`set_price_lines` 的索引）：照順序第一條離 y 不超過 `tolerance` px 的
    /// （網站 useChartDrag findPriceAtY，容差預設 6）。哪幾條能拖由 App 決定
    pub fn price_line_at(&self, y: f64, tolerance: f64) -> Option<usize> {
        self.price_lines.iter().position(|l| {
            self.price_line_y(l)
                .is_some_and(|ly| (y - ly).abs() <= tolerance)
        })
    }

    /// 圖上的交易線（部位、委託、停損停利、預覽單；見 `render::trade_lines`）：橫線＋右邊一組框，畫在疊層。
    /// `surface` 是文字框和按鈕的底色（圖的背景色，蓋住後面的 K 棒）。空的清掉
    pub fn set_trade_lines(&mut self, lines: Vec<TradeLine>, surface: &str) {
        self.trade_lines = lines;
        self.trade_line_styles.clear();
        self.trade_surface = surface.into();
    }

    /// 每條交易線額外的樣子（線型、空心數量框、小牌），照索引對 `set_trade_lines` 的線；比線少的當預設。
    /// `set_trade_lines` 會清掉它（索引對不上舊的），所以每次換線之後再呼叫；不呼叫＝原本的樣子
    pub fn set_trade_line_styles(&mut self, styles: Vec<TradeLineStyle>) {
        self.trade_line_styles = styles;
    }

    /// 價格軸旁的「＋」（條件線設計 12/4：滑鼠靠近價格軸時，在那個價一顆，點了拉一條線）：圖區右緣內一顆 18×18 實心方塊，
    /// 置中在主數列那個價的 y。價要先對好檔位（`snap_price`）；`color` 是底色，「＋」自動挑黑白。None 清掉
    pub fn set_axis_plus(&mut self, plus: Option<(f64, &str)>) {
        self.axis_plus = plus.map(|(p, c)| (p, c.into()));
    }

    /// 游標（圖區座標）有沒有點到「＋」
    pub fn axis_plus_at(&self, x: f64, y: f64) -> bool {
        self.axis_plus_box()
            .is_some_and(|(l, t)| x >= l && x < l + AXIS_PLUS && y >= t && y < t + AXIS_PLUS)
    }

    /// 「＋」的左、上；價換不出 y 或跑出圖區就沒有
    fn axis_plus_box(&self) -> Option<(f64, f64)> {
        let y = self.series_price_to_y(Source::Candles, self.axis_plus.as_ref()?.0)?;
        (0.0..=self.pane_height).contains(&y).then(|| {
            (
                self.pane_width - 2.0 - AXIS_PLUS,
                (y - AXIS_PLUS / 2.0).floor(),
            )
        })
    }

    /// 游標（圖區座標）在哪條交易線的哪個部分：框優先，再來是離 7px 內最近的線。拖線改價用 `series_y_to_price`
    pub fn trade_line_at(&self, x: f64, y: f64) -> Option<(usize, TradeLinePart)> {
        trade_lines::hit(&self.place_trade_lines(), x, y)
    }

    /// `trade_line_at`，離線多近算點到線由呼叫端給（預設 7；手機手指粗，可以放到 16–24）
    pub fn trade_line_at_within(
        &self,
        x: f64,
        y: f64,
        tolerance: f64,
    ) -> Option<(usize, TradeLinePart)> {
        trade_lines::hit_within(&self.place_trade_lines(), x, y, tolerance)
    }

    fn place_trade_lines(&self) -> Vec<trade_lines::Placed> {
        let ys: Vec<Option<f64>> = (self.trade_lines.iter())
            .map(|l| self.series_price_to_y(l.series, l.price))
            .collect();
        let avoid: Vec<_> = (self.place_time_marks().iter())
            .filter_map(|m| m.1)
            .map(|(left, w, top)| (left, left + w, top, top + TIME_MARK_H))
            .chain((self.trade_line_keepout.iter()).map(|&(x, y, w, h)| (x, x + w, y, y + h)))
            .chain(self.volume_profile_box())
            .collect();
        trade_lines::layout_styled(
            &self.trade_lines,
            &self.trade_line_styles,
            &ys,
            &avoid,
            self.pane_width,
            self.price_area_bottom(),
            self.measurer.as_ref(),
        )
    }

    /// 價格區的下緣：主圖畫了量柱時是量柱區的上緣（交易線、價格膠囊不畫進量能區，出了價格區就當跑出畫面），不然是整個圖區
    fn price_area_bottom(&self) -> f64 {
        match &self.options.volume {
            Some(v) if self.bars.iter().any(|b| b.volume != 0.0) => {
                self.pane_height * v.scale_margin_top.clamp(0.0, 1.0)
            }
            _ => self.pane_height,
        }
    }

    /// 畫得出來的量價分布：開了買賣差、手上卻是日 K 估算（不分買賣）的不算
    fn shown_volume_profile(&self) -> Option<&VolumeProfile> {
        (self.volume_profile.as_ref())
            .filter(|vp| !(self.vp_delta && vp.mode == VpMode::DailyApprox))
    }

    /// 靠右的量價分布長條區（左, 右, 上, 下）：交易線的框讓開，不蓋住掛單那個價位的量
    fn volume_profile_box(&self) -> Option<(f64, f64, f64, f64)> {
        let (vp, fv) = (
            self.shown_volume_profile()?,
            self.price_scale.first_value()?,
        );
        if self.vp_left || self.price_scale.is_empty() {
            return None;
        }
        let ys = (vp.levels.iter()).map(|l| self.price_scale.price_to_coordinate(l.price, fv));
        let (top, bottom) = ys.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), y| {
            (a.min(y), b.max(y))
        });
        let half = volume_profile::BAR_H / 2.0;
        let (top, bottom) = ((top - half).max(0.0), (bottom + half).min(self.pane_height));
        let w = self.width - self.left_axis_width;
        let hw = volume_profile::histogram_width_with(w, self.pane_width, self.vp_width_ratio);
        (bottom > top).then_some((self.pane_width - hw, self.pane_width, top, bottom))
    }

    /// 風險報酬區（None 清掉）
    pub fn set_rr_zone(&mut self, zone: Option<RrZone>) {
        self.rr_zone = zone;
    }

    /// App 自己畫在圖區上的框（移進圖區的膠囊、資訊列、畫線工具列）：交易線的框疊到就往左讓。
    /// 每個是 (x, y, 寬, 高)，圖區座標（跟 `trade_line_at` 一樣）；空的清掉
    pub fn set_trade_line_keepout(&mut self, rects: Vec<(f64, f64, f64, f64)>) {
        self.trade_line_keepout = rects;
    }

    /// 量價分布的價值區淡色底（None 清掉）
    pub fn set_value_area(&mut self, va: Option<ValueArea>) {
        self.value_area = va;
    }

    /// K 棒讓開右邊的量價分布：時間軸只用到量價分布左邊，最新幾根不會被長條蓋住（jay 12/4「vp 也會擠」）。
    /// 預設 false＝網站原樣（長條疊在 K 棒上）。量價分布貼左緣或沒有量價分布時不讓；多窗格時副圖一起讓，K 棒對齊
    pub fn set_volume_profile_reserve(&mut self, reserve: bool) {
        self.vp_reserve = reserve;
    }

    /// 量價分布貼左緣（網站 side='left'）；預設 false＝貼右緣
    pub fn set_volume_profile_left(&mut self, left: bool) {
        self.vp_left = left;
    }

    /// 量價分布長條區佔圖區寬的比例（夾在 0.05–0.5，最少 40px）；None＝網站的 18%／12%（預設）。
    /// 有開 `set_volume_profile_reserve` 時 K 棒讓的寬跟著變
    pub fn set_volume_profile_width(&mut self, ratio: Option<f64>) {
        self.vp_width_ratio = ratio;
    }

    /// 價值區（`set_value_area` 給的 VAH～VAL）外面的長條畫淡；預設 false＝網站原樣。沒給價值區時沒作用
    pub fn set_volume_profile_dim_outside(&mut self, dim: bool) {
        self.vp_dim_outside = dim;
    }

    /// 量價分布改畫每個價位的外盤減內盤（`VpStyle::delta`）；預設 false。日 K 估算那種開著就什麼都不畫
    pub fn set_volume_profile_delta(&mut self, on: bool) {
        self.vp_delta = on;
    }

    /// 時間點的直線＋字（見 `TimeMark`）；空的清掉
    pub fn set_time_marks(&mut self, marks: Vec<TimeMark>) {
        self.time_marks = marks;
    }

    /// 換 K 棒（實體、影線）的漲跌色：美股綠漲紅跌時呼叫端把兩色對調傳進來（桌面 KChart::colored 同）。
    /// 量柱色不動（App 可能用淡一點的），要換一起叫 `set_volume_colors`
    pub fn set_up_down_colors(&mut self, up: &str, down: &str) {
        let c = &mut self.options.candlestick;
        (c.up_color, c.wick_up_color) = (up.into(), up.into());
        (c.down_color, c.wick_down_color) = (down.into(), down.into());
    }

    /// 換量柱的漲跌色（例如漲跌色 50% 透明）；這張圖沒畫量柱時不做事
    pub fn set_volume_colors(&mut self, up: &str, down: &str) {
        if let Some(v) = self.options.volume.as_mut() {
            (v.up_color, v.down_color) = (up.into(), down.into());
        }
    }

    /// App 換主題時開著的圖直接換色（不用重建）：軸上的字、圖底、縱橫格線、兩軸和時間軸的軸線。
    /// 軸線色建圖時已複製進各軸，這裡連各軸一起改
    pub fn set_colors(&mut self, text: &str, background: &str, grid: &str, border: &str) {
        let o = &mut self.options;
        (o.text_color, o.background) = (text.into(), background.into());
        (o.grid_vert.color, o.grid_horz.color) = (grid.into(), grid.into());
        for ps in [&mut o.right_price_scale, &mut o.left_price_scale] {
            ps.border_color = border.into();
        }
        o.time_scale.border_color = border.into();
        for s in [
            &mut self.price_scale,
            &mut self.left_scale,
            &mut self.volume_scale,
        ] {
            s.set_border_color(border);
        }
        self.time_scale.set_border_color(border);
        for (_, s) in &mut self.overlays {
            s.set_border_color(border);
        }
    }

    /// 圖區正中間淡淡的大字（「模擬」：圖上畫著模擬的部位或委託時，不會被當成真的），畫在格線上面、K 棒後面。
    /// 顏色由呼叫端給（要很淡，例如 `rgba(255, 255, 255, 0.06)`）；`text` 空字串清掉
    pub fn set_watermark(&mut self, text: &str, color: &str) {
        self.watermark = (text.into(), color.into());
    }

    /// 浮水印的字乘上這個倍數（預設 1；jay 12/4 選 App 交易線那個縮成 0.5）。上限算法不變，先算再乘
    pub fn set_watermark_scale(&mut self, scale: f64) {
        self.watermark_scale = scale;
    }

    /// 風險報酬區上的字；沒有風險報酬區時不畫。`RrLabels::default()` 清掉
    pub fn set_rr_labels(&mut self, labels: RrLabels) {
        self.rr_labels = labels;
    }

    /// 主價格軸第一個數列的自動縮放只看這些價格，不看資料（網站模擬器 makeExtrasOnlyAutoscale：停損、停利、進場、
    /// 現價…都在畫面裡，拖線時軸跟著變）；空的＝照資料（預設）
    pub fn set_autoscale_prices(&mut self, prices: Vec<f64>) {
        self.autoscale_prices = prices;
    }

    /// 兩條線之間填色（全部換掉），畫在所有數列底下
    pub fn set_bands(&mut self, bands: Vec<Band>) {
        self.bands = bands;
    }

    /// 一段時間的直條底色（全部換掉），畫在格線上面、所有數列底下
    pub fn set_time_bands(&mut self, bands: Vec<TimeBand>) {
        self.time_bands = bands;
        self.time_band_labels.clear();
    }

    /// 色帶頂上置中寫一行字（照索引對 `set_time_bands`，要在它後面叫；空字串不寫）：色帶代表多少（回撤 -19.2%）。
    /// 色帶比字窄就不寫
    pub fn set_time_band_labels(&mut self, labels: Vec<String>) {
        self.time_band_labels = labels;
    }

    /// 量價分布（網站 VolumeProfileOverlay），None＝不畫。價位照主價格軸換 y
    pub fn set_volume_profile(&mut self, vp: Option<VolumeProfile>) {
        self.volume_profile = vp;
    }

    /// 標記照時間排（同一根的保持原本順序：排前面的離 K 棒近，後面的往外疊）。lightweight-charts 要呼叫端先排好，
    /// 沒排時同一根的標記會疊在一起；App 把事件、法說會、型態、成交幾份併成一份時不用自己排
    pub fn set_markers(&mut self, mut markers: Vec<SeriesMarker>) {
        markers.sort_by_key(|m| m.time.timestamp());
        self.markers = markers;
    }

    /// 點哪一條線（網站 BrokerCumulativeChart 點圖選分點）：游標那一根上每條線的值換成 y，取上下最近的一條，
    /// 差不到 `max_dy`（網站 12）才算。那一根沒值的線用前後有值的點內插，在第一點之前、最後一點之後用頭尾的值。
    /// 只看上下距離（跟 `ChartStack::hit_test` 照 lightweight-charts 3px 的不同），游標在時間軸範圍外回 None
    pub fn nearest_line(&self, x: f64, y: f64, max_dy: f64) -> Option<usize> {
        let i = usize::try_from(self.time_scale.coordinate_to_index(x))
            .ok()
            .filter(|&i| i < self.n_points())?;
        (self.lines.iter().enumerate())
            .filter_map(|(li, l)| {
                let pts: Vec<(usize, f64)> = (l.values.iter().enumerate())
                    .filter_map(|(k, v)| Some((k, (*v)?)))
                    .collect();
                let v = match pts.binary_search_by_key(&i, |p| p.0) {
                    Ok(k) => pts[k].1,
                    // 那一根沒值：前後各找最近有值的點內插
                    Err(after) => match (after.checked_sub(1).map(|k| pts[k]), pts.get(after)) {
                        (Some((a, va)), Some(&(b, vb))) => {
                            va + (vb - va) * (i - a) as f64 / (b - a) as f64
                        }
                        (Some((_, v)), None) | (None, Some(&(_, v))) => v,
                        (None, None) => return None,
                    },
                };
                let dy = (self.series_price_to_y(Source::Line(li), v)? - y).abs();
                Some((li, dy))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|b| b.1 < max_dy)
            .map(|b| b.0)
    }

    /// 網站的畫線（`/api/drawings`），畫在 K 棒上、標記後面
    pub fn set_drawings(&mut self, drawings: Vec<Drawing>) {
        self.drawings = drawings;
    }

    /// 點 (x, y)（圖區 media 座標）選到第幾條畫線：網站點擊選取的規則，離存的點不到 15px
    pub fn drawing_at(&self, x: f64, y: f64) -> Option<usize> {
        self.drawing_handle_at(x, y).map(|(i, _)| i)
    }

    /// 拖曳控制點：(x, y) 在第幾條的第幾個點上（同 drawing_at 的規則）
    pub fn drawing_handle_at(&self, x: f64, y: f64) -> Option<(usize, usize)> {
        // 只有線的圖 first_bar 照時間點數、bars 是空的：畫線只在 K 棒圖上，沒有就 None
        let fv = self.bars.get(self.first_bar()?)?.close;
        drawings::hit_test(&self.drawings, x, y, &|t| self.drawing_x(t), &|p| {
            Some(self.price_scale.price_to_coordinate(p, fv))
        })
    }

    /// 網站 mouseToPoint（不含磁吸）：滑鼠在哪一根（那根的時間）、y 換成價格。右邊空白處沒有 K 棒回 None。
    /// 拖曳時把這個點換進那條、set_drawings，放開再 PUT /api/drawings/{stock}/{id} 的 points。
    pub fn drawing_point_at(&self, x: f64, y: f64) -> Option<DrawingPoint> {
        // 只有線的圖 first_bar 照時間點數、bars 是空的：畫線只在 K 棒圖上，沒有就 None
        let fv = self.bars.get(self.first_bar()?)?.close;
        let t = self
            .time_scale
            .index_to_time(self.time_scale.coordinate_to_index(x))?;
        Some(DrawingPoint {
            time: drawings::site_time(t),
            price: self.price_scale.coordinate_to_price(y, fv),
        })
    }

    /// 整條平移：第 `i` 條畫線從游標按下的 (x0, y0) 拖到 (x1, y1)，回平移後的點（App 拿去 `set_drawings`，放開再存）。
    /// 時間照 K 棒數移（拖過幾根就每個點都移幾根），價格照像素移（對數軸也是整條一起平移）。
    /// 有一個點會移出 K 棒範圍（最左一根之前、最後一根之後）、或那條不存在、不在 K 棒上，回 None：App 就停在上一個位置
    pub fn move_drawing(
        &self,
        i: usize,
        (x0, y0): (f64, f64),
        (x1, y1): (f64, f64),
    ) -> Option<Vec<DrawingPoint>> {
        let fv = self.bars.get(self.first_bar()?)?.close;
        let ts = &self.time_scale;
        let shift = ts.coordinate_to_index(x1) - ts.coordinate_to_index(x0);
        let dy = y1 - y0;
        (self.drawings.get(i)?.points.iter())
            .map(|p| {
                let from = drawings::time_candidates(&p.time)
                    .into_iter()
                    .find_map(|t| ts.time_to_index(t, false))?;
                let t = ts.index_to_time(from + shift)?;
                let y = self.price_scale.price_to_coordinate(p.price, fv) + dy;
                Some(DrawingPoint {
                    time: drawings::site_time(t),
                    price: self.price_scale.coordinate_to_price(y, fv),
                })
            })
            .collect()
    }

    /// safeTimeToCoordinate：時間要剛好是某一根（timeToCoordinate），不然 None
    fn drawing_x(&self, time: &str) -> Option<f64> {
        drawings::time_candidates(time).into_iter().find_map(|t| {
            let i = self.time_scale.time_to_index(t, false)?;
            Some(self.time_scale.index_to_coordinate(i))
        })
    }

    pub fn set_axis_pills(&mut self, pills: Vec<AxisPill>) {
        self.axis_pills = pills;
    }

    /// 建圖後改 `pills_min_ticks`、`pills_keep_alternate_ticks`：同一張圖換一種標的、膠囊要改成固定貼軸（0、false）時用
    pub fn set_pill_thinning(&mut self, min_ticks: usize, keep_alternate: bool) {
        self.options.pills_min_ticks = min_ticks;
        self.options.pills_keep_alternate_ticks = keep_alternate;
    }

    /// 固定畫在圖區、貼右價格軸那側的膠囊（試算的停損、停利這類可拖的線）：跟 `dropped_pills_in_pane` 移進來的同一套排法，
    /// 不管那個選項開沒開；不佔 pills_min_ticks／pills_keep_alternate_ticks 的名額，也不算進 `pills_axis_width`，
    /// 拖線時軸寬不會跳
    pub fn set_pane_pills(&mut self, pills: Vec<AxisPill>) {
        self.pane_pills = pills;
    }

    /// 圖區右邊固定留一欄（CSS px，0＝不留）給 `set_pane_pills` 的名牌：時間軸、線和帶狀填色只畫到欄的左邊，
    /// 拖到哪裡都留著。名牌左緣對齊、只上下錯開，各用一條同色細線接到自己那條線在畫面最右的點；
    /// 那一點不是線的最新一筆時只寫名字；高度放不下的，`emphasis` 的先留、其他照清單順序。
    /// 只給線圖用（K 棒、直方圖不裁）；名牌的值要是 `PillValue::Line`／`LineLast`
    pub fn set_pane_pill_column(&mut self, width: f64) {
        self.pane_pill_column = width.max(0.0);
    }

    /// 欄開著時，x 超過圖區（欄左緣）的點不畫
    fn left_of_column(&self, index: i64) -> bool {
        self.pane_pill_column == 0.0
            || self.time_scale.index_to_coordinate_f(index as f64) <= self.time_scale.width()
    }

    /// 欄裡的名牌和它們的接線
    fn draw_pill_column(&self, ctx: &mut Canvas, scope: &Scope) {
        let right = match self.time_scale.visible_strict_range() {
            Some((_, r)) if r >= 0 => r,
            _ => return,
        };
        // (清單裡第幾個, 接線起點, 名牌)
        let mut items: Vec<(usize, (f64, f64), Pill)> = (self.pane_pills.iter().enumerate())
            .filter_map(|(k, a)| {
                let (PillValue::Line(li) | PillValue::LineLast(li)) = a.value else {
                    return None;
                };
                let vals = &self.lines.get(li)?.values;
                let (j, v) = (0..vals.len() as i64)
                    .rev()
                    .filter(|&j| j <= right && self.left_of_column(j))
                    .find_map(|j| Some((j, vals[j as usize]?)))?;
                let mut pill = self.position_pills(std::slice::from_ref(a), false).pop()?;
                let (fv, _) = self.line_first_value(li)?;
                pill.y = self.scale_of(Source::Line(li))?.price_to_coordinate(v, fv);
                if vals.iter().rposition(Option::is_some) != Some(j as usize) {
                    pill.text.clear();
                }
                let from = (self.time_scale.index_to_coordinate(j), pill.y);
                Some((k, from, pill))
            })
            .collect();
        let (top, bottom) = (self.pill_top(), self.price_area_bottom());
        let room = ((bottom - top) / axis_pills::MIN_GAP).max(0.0) as usize;
        if items.len() > room {
            items.sort_by_key(|(k, _, p)| (!p.emphasis, *k));
            items.truncate(room);
        }
        items.sort_by(|a, b| a.2.y.total_cmp(&b.2.y));
        let mut pills: Vec<Pill> = items.iter().map(|i| i.2.clone()).collect();
        axis_pills::de_overlap(&mut pills, top, bottom);
        let edge = self.pane_width - self.pane_pill_column;
        ctx.save();
        ctx.scale(scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
        ctx.set_line_width(1.0);
        for ((_, (x, y), _), p) in items.iter().zip(&pills) {
            ctx.set_stroke_style(&p.color);
            ctx.begin_path();
            ctx.move_to(*x, *y);
            ctx.line_to(edge + axis_pills::LEFT_INSET, p.y);
            ctx.stroke();
        }
        ctx.restore();
        axis_pills::draw_sized(
            ctx,
            scope,
            self.pane_width,
            Some(edge),
            &pills,
            self.measurer.as_ref(),
            self.options.pill_font_size,
        );
    }

    /// 畫線之前先過一次的顏色函式（例如換主題後，跟圖底分不開的固定線色調深或調亮）。套在線、
    /// 線的十字線圓點和最新值、價格軸膠囊；原色照留，換掉函式下一次畫就生效。跟 K 棒漲跌色一樣的不經過它。
    /// 圖例用 `paint` 拿同一個結果
    pub fn set_line_paint(&mut self, paint: Option<ColorPaint>) {
        self.line_paint = paint;
    }

    /// 細框膠囊（`outline_on`）的字色：字要的對比比線高，跟 `set_line_paint` 分開給。吃膠囊原本的顏色；
    /// 框和線照 `paint`。None（預設）＝字跟框同色。K 棒漲跌色一樣不經過
    pub fn set_text_paint(&mut self, paint: Option<ColorPaint>) {
        self.text_paint = paint;
    }

    /// 這個顏色的線實際畫出來的顏色
    pub fn paint(&self, color: &str) -> String {
        self.painted(&self.line_paint, color)
            .unwrap_or_else(|| color.to_string())
    }

    /// `color` 過 `f` 的結果；沒給函式、或是 K 棒漲跌色就 None
    fn painted(&self, f: &Option<ColorPaint>, color: &str) -> Option<String> {
        let c = &self.options.candlestick;
        (f.as_ref())
            .filter(|_| color != c.up_color && color != c.down_color)
            .map(|f| f(color))
    }

    /// 貼整張圖左緣的膠囊（網站 AxisPills `axis: 'left'`，基本面雙軸圖）；跟右邊的分開去重疊
    pub fn set_left_axis_pills(&mut self, pills: Vec<AxisPill>) {
        self.left_axis_pills = pills;
    }

    pub fn set_lines(&mut self, lines: Vec<Line>) {
        self.lines = lines;
        self.rebuild_overlays();
        self.refresh_base();
    }

    /// 換掉所有主價格軸上的直方圖，逐根對齊時間點。畫在 K 棒、成交量之後，線之前。
    pub fn set_histograms(&mut self, histograms: Vec<Histogram>) {
        self.histograms = histograms;
        self.rebuild_overlays();
        self.refresh_base();
    }

    fn has_candles(&self) -> bool {
        !self.bars.is_empty()
    }

    fn on_volume_scale(&self, s: Source) -> bool {
        self.overlay_of(s).is_none()
            && matches!(s, Source::Line(i) if self.lines.get(i).is_some_and(|l| l.options.volume_scale))
    }

    /// 直方圖或線掛的自訂疊加價格軸
    fn overlay_of(&self, s: Source) -> Option<&OverlayScale> {
        match s {
            Source::Histogram(i) => self.histograms.get(i)?.options.overlay_scale.as_ref(),
            Source::Line(i) => self.lines.get(i)?.options.overlay_scale.as_ref(),
            _ => None,
        }
    }

    fn overlay_index(&self, s: Source) -> Option<usize> {
        let id = &self.overlay_of(s)?.id;
        self.overlays.iter().position(|(k, _)| k == id)
    }

    /// 在任何疊加價格軸上（成交量軸或自訂的）：不參與主軸、左軸的縮放，十字線不吸
    fn on_overlay(&self, s: Source) -> bool {
        self.on_volume_scale(s) || self.overlay_of(s).is_some()
    }

    /// 照數列用到的名字建疊加價格軸（同名的照第一個數列給的上下留白）；名字沒變的保留原本的狀態
    fn rebuild_overlays(&mut self) {
        let mut want: Vec<OverlayScale> = Vec::new();
        let opts = self
            .histograms
            .iter()
            .map(|h| &h.options.overlay_scale)
            .chain(self.lines.iter().map(|l| &l.options.overlay_scale));
        for o in opts.flatten() {
            if !want.iter().any(|w| w.id == o.id) {
                want.push(o.clone());
            }
        }
        let mut old = std::mem::take(&mut self.overlays);
        for o in want {
            let sc = match old.iter().position(|(k, _)| *k == o.id) {
                Some(i) => old.swap_remove(i).1,
                None => {
                    let po = PriceScaleOptions {
                        scale_margins_top: o.margin_top,
                        scale_margins_bottom: o.margin_bottom,
                        ..Default::default()
                    };
                    let mut sc = PriceScale::new(po, self.options.font_size);
                    sc.set_height(self.pane_height);
                    sc
                }
            };
            self.overlays.push((o.id, sc));
        }
    }

    /// 各自訂疊加價格軸：掛在上面的直方圖、線照加入順序當 sources 重算
    fn recalculate_overlay_scales(&mut self) {
        // 疊加軸（網站雙軸的另一軸、本益比河流）也讓開資訊列
        let top = self.price_scale.min_top_px();
        for k in 0..self.overlays.len() {
            let mut sources = Vec::new();
            self.push_sources_where(&mut sources, |c, s| c.overlay_index(s) == Some(k));
            let sc = &mut self.overlays[k].1;
            sc.set_min_top_px(top);
            sc.set_sources(sources);
            sc.recalculate_price_range();
        }
    }

    /// Series.firstValue：K 棒、成交量是可見第一根，直方圖、線是可見第一個有值的點；數列不存在是 None
    fn series_first_value(&self, s: Source) -> Option<f64> {
        match s {
            Source::Candles | Source::Volume => {
                let b = self.bars.get(self.first_bar()?)?;
                Some(if s == Source::Candles {
                    b.close
                } else {
                    b.volume
                })
            }
            Source::Histogram(i) if i >= self.histograms.len() => None,
            Source::Line(i) if i >= self.lines.len() => None,
            _ => self.first_value_of(s).map(|(v, _)| v),
        }
    }

    /// 掛在左軸的直方圖或線（成交量軸上的線不算）
    fn on_left_scale(&self, s: Source) -> bool {
        match s {
            _ if self.overlay_of(s).is_some() => false,
            Source::Histogram(i) => self.histograms.get(i).is_some_and(|h| h.options.left_scale),
            Source::Line(i) => self
                .lines
                .get(i)
                .is_some_and(|l| l.options.left_scale && !l.options.volume_scale),
            _ => false,
        }
    }

    fn axis_scale(&self, left: bool) -> &PriceScale {
        if left {
            &self.left_scale
        } else {
            &self.price_scale
        }
    }

    fn axis_width(&self, left: bool) -> f64 {
        if left {
            self.left_axis_width
        } else {
            self.price_axis_width
        }
    }

    /// 數列所在的價格軸；成交量軸上的線在沒開成交量時沒有軸（不畫）
    fn scale_of(&self, s: Source) -> Option<&PriceScale> {
        if let Some(k) = self.overlay_index(s) {
            Some(&self.overlays[k].1)
        } else if s == Source::Volume || self.on_volume_scale(s) {
            (self.options.volume.is_some() && self.has_candles()).then_some(&self.volume_scale)
        } else {
            Some(self.axis_scale(self.on_left_scale(s)))
        }
    }

    fn n_points(&self) -> usize {
        self.time_scale.points().len()
    }

    /// 直方圖或線的值（逐根對齊時間點）
    fn values_of(&self, s: Source) -> &[Option<f64>] {
        match s {
            Source::Histogram(i) => &self.histograms[i].values,
            Source::Line(i) => &self.lines[i].values,
            _ => &[],
        }
    }

    fn value_at(&self, s: Source, i: i64) -> Option<f64> {
        if i < 0 || i as usize >= self.n_points() {
            return None;
        }
        self.values_of(s).get(i as usize).copied().flatten()
    }

    /// Series.firstValue（直方圖、線）：可見範圍左邊（含）往右第一個有值的點
    fn first_value_of(&self, s: Source) -> Option<(f64, i64)> {
        let (l, _) = self.time_scale.visible_strict_range()?;
        let n = self.n_points().min(self.values_of(s).len()) as i64;
        (l.max(0)..n).find_map(|i| self.value_at(s, i).map(|v| (v, i)))
    }

    fn line_value(&self, li: usize, i: i64) -> Option<f64> {
        self.value_at(Source::Line(li), i)
    }

    fn line_first_value(&self, li: usize) -> Option<(f64, i64)> {
        self.first_value_of(Source::Line(li))
    }

    /// 直方圖、線的可見點（visibleTimedValues，extendedRange：左右各多一個有值的點）：(索引, 值)
    fn visible_values(&self, s: Source) -> Vec<(i64, f64)> {
        let Some((l, r)) = self.time_scale.visible_strict_range() else {
            return Vec::new();
        };
        let n = self.n_points().min(self.values_of(s).len()) as i64;
        let idx: Vec<i64> = (0..n).filter(|&i| self.value_at(s, i).is_some()).collect();
        let (from, to) = extended_range(&idx, l, r);
        idx[from..to]
            .iter()
            .filter(|&&i| self.left_of_column(i))
            .map(|&i| (i, self.value_at(s, i).unwrap()))
            .collect()
    }

    /// series.update：同一個時間就改最後一根，比較新就加一根。
    pub fn update(&mut self, bar: Bar) {
        match self.bars.last_mut() {
            Some(last) if last.time.timestamp() == bar.time.timestamp() => *last = bar,
            _ => self.bars.push(bar),
        }
        self.time_scale.update_series_time(bar.time);
        self.fit_volume_margin();
    }

    /// 量全是 0（港股指數、VIX）：量柱不畫，下緣留給量的那段也收回來給價格（下緣同上緣）
    fn fit_volume_margin(&mut self) {
        if self.options.volume.is_none() {
            return;
        }
        let ps = &self.options.right_price_scale;
        let m = if self.bars.iter().any(|b| b.volume != 0.0) {
            ps.scale_margins_bottom
        } else {
            ps.scale_margins_top
        };
        self.price_scale.set_scale_margins_bottom(m);
    }

    fn is_up(b: &Bar) -> bool {
        b.open <= b.close
    }

    /// 每根都是 o=h=l=c（只有收盤價的資料）；只有一根的照畫 K 棒
    fn closes_only(&self) -> bool {
        self.bars.len() > 1
            && (self.bars.iter())
                .all(|b| b.open == b.close && b.high == b.close && b.low == b.close)
    }

    /// 可見範圍左邊第一個時間點（含）的索引（Series.firstBar；K 棒索引就是時間點索引）
    fn first_bar(&self) -> Option<usize> {
        let (left, _) = self.time_scale.visible_strict_range()?;
        let pos = if left <= 0 { 0 } else { left as usize };
        // 一目先行帶的留白在最後一根 K 棒後面：K 棒圖拿這個索引查 bars，不能超過最後一根
        // shortcut: 網站這時 K 棒沒有 firstValue（不畫最新價線），這裡改用最後一根；要完全一樣再分開 K 棒和線的 first
        (pos < self.n_points()).then(|| match self.bars.len() {
            0 => pos,
            n => pos.min(n - 1),
        })
    }

    /// Pane 重算價格軸：可見 K 棒的最低到最高。
    fn recalculate_price_scale(&mut self) {
        let opts = &self.options.candlestick;
        let mut source = PriceSource {
            first_value: None,
            range: None,
            margins: self.marker_margins(),
            base: 1.0 / opts.price_min_move,
            zorder: 0,
            formatter: opts
                .price_format
                .clone()
                .unwrap_or_else(|| Formatter::price(opts.price_precision, opts.price_min_move)),
        };
        if let (Some((l, r)), Some(first), true) = (
            self.time_scale.visible_strict_range(),
            self.first_bar(),
            self.has_candles(),
        ) {
            source.first_value = Some((self.bars[first].close, first as i64));
            let s = l.max(0) as usize;
            let e = (r.min(self.bars.len() as i64 - 1)).max(-1);
            let mut range: Option<PriceRange> = None;
            if e >= s as i64 {
                for b in &self.bars[s..=(e as usize)] {
                    range = Some(match range {
                        None => PriceRange::new(b.low.min(b.high), b.high.max(b.low)),
                        Some(r) => PriceRange::new(
                            r.min_value().min(b.low).min(b.high),
                            r.max_value().max(b.high).max(b.low),
                        ),
                    });
                }
            }
            // 網站 KLineSeries 的 autoscaleInfoProvider：K 棒有範圍時，把要算的價格線併進去
            source.range = range.map(|r| {
                self.price_lines
                    .iter()
                    .filter(|l| l.autoscale && l.series == Source::Candles)
                    .fold(r, |r, l| {
                        PriceRange::new(r.min_value().min(l.price), r.max_value().max(l.price))
                    })
            });
        }
        // 順序＝加入順序：K 棒、直方圖、線（成交量在自己的價格軸）；排第一的決定刻度格式
        let mut sources = Vec::new();
        if self.has_candles() {
            sources.push(source);
        }
        self.push_value_sources(&mut sources, false);
        let (lo, hi) = self
            .autoscale_prices
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &p| {
                (lo.min(p), hi.max(p))
            });
        if let (true, Some(first)) = (lo <= hi, sources.first_mut()) {
            first.range = Some(PriceRange::new(lo, hi));
        }
        self.price_scale.set_sources(sources);
        // Pane.recalculatePriceScale：拖曳縮放過（autoScale 關掉）就不再跟著資料重算
        if self.price_scale.is_auto_scale() {
            self.price_scale.recalculate_price_range();
        }
        let mut left = Vec::new();
        self.push_value_sources(&mut left, true);
        self.left_scale.set_sources(left);
        if self.left_scale.is_auto_scale() {
            self.left_scale.recalculate_price_range();
        }
        self.recalculate_overlay_scales();
    }

    /// 右軸（left＝false）或左軸上的直方圖、線，照加入順序接在 sources 後面
    fn push_value_sources(&self, sources: &mut Vec<PriceSource>, left: bool) {
        self.push_sources_where(sources, |c, s| {
            !c.on_overlay(s) && c.on_left_scale(s) == left
        });
    }

    /// 符合條件的直方圖、線，照加入順序接在 sources 後面
    fn push_sources_where(
        &self,
        sources: &mut Vec<PriceSource>,
        want: impl Fn(&Self, Source) -> bool,
    ) {
        let value_sources: Vec<Source> = (0..self.histograms.len())
            .map(Source::Histogram)
            .chain((0..self.lines.len()).map(Source::Line))
            .filter(|&s| want(self, s))
            .collect();
        for s in value_sources {
            let (formatter, hist_base) = match s {
                Source::Histogram(i) => {
                    let o = &self.histograms[i].options;
                    (o.price_format.clone(), Some(o.base))
                }
                Source::Line(i) => (self.lines[i].options.price_format.clone(), None),
                _ => unreachable!("value_sources 只有直方圖和線"),
            };
            let mut src = PriceSource {
                first_value: self.first_value_of(s),
                range: None,
                margins: None,
                base: formatter.base(),
                zorder: sources.len() as i32,
                formatter,
            };
            if let Some((l, r)) = self.time_scale.visible_strict_range() {
                for i in l.max(0)..=r {
                    if let Some(v) = self.value_at(s, i) {
                        src.range = Some(match src.range {
                            None => PriceRange::new(v, v),
                            Some(p) => PriceRange::new(p.min_value().min(v), p.max_value().max(v)),
                        });
                    }
                }
            }
            let capped = hist_base.is_some() || self.is_spike_net(s);
            if let (true, Some(r)) = (capped, src.range) {
                let (lo, hi) = self.spike_caps();
                let clamp = |v: f64| {
                    v.min(hi.unwrap_or(f64::INFINITY))
                        .max(lo.unwrap_or(f64::NEG_INFINITY))
                };
                src.range = Some(PriceRange::new(clamp(r.min_value()), clamp(r.max_value())));
            }
            // 直方圖的 autoscale 併進 base
            if let Some(b) = hist_base {
                let br = PriceRange::new(b, b);
                src.range = Some(src.range.map_or(br, |r| r.merge(&br)));
            }
            sources.push(src);
        }
    }

    /// 線的可見點（左右各多一個有值的點）
    fn line_points(&self, li: usize) -> Vec<LinePoint> {
        let (Some((fv, _)), Some(scale)) =
            (self.line_first_value(li), self.scale_of(Source::Line(li)))
        else {
            return Vec::new();
        };
        let pts: Vec<LinePoint> = self
            .visible_values(Source::Line(li))
            .into_iter()
            .map(|(i, v)| LinePoint {
                x: self.time_scale.index_to_coordinate_f(i as f64),
                y: scale.price_to_coordinate_fast(v, fv),
            })
            .collect();
        if self.is_spike_net(Source::Line(li)) && self.spike_caps() != (None, None) {
            // 線寬的一半留在圖內
            let half = self.lines[li].options.width / 2.0;
            let top = self.price_scale.min_top_px() + half;
            return clip_points(&pts, top, self.pane_height - half);
        }
        pts
    }

    fn is_spike_net(&self, s: Source) -> bool {
        matches!((&self.options.spike_net, s), (Some((n, _)), Source::Line(i)) if *n == i)
    }

    /// `spike_label` 的上下限 (下限, 上限)：可見範圍每根取各直方圖最大（最小）的值，正的去掉最大兩根後的最大值 ×1.3、
    /// 負的同樣看絕對值；沒有柱子超過那一邊就是 None
    fn spike_caps(&self) -> (Option<f64>, Option<f64>) {
        let Some((l, r)) = self
            .options
            .spike_label
            .as_ref()
            .and(self.time_scale.visible_strict_range())
        else {
            return (None, None);
        };
        let per_bar = |pick: fn(f64, f64) -> f64| -> Vec<f64> {
            (l.max(0)..=r)
                .filter_map(|i| {
                    (0..self.histograms.len())
                        .filter_map(|h| self.value_at(Source::Histogram(h), i))
                        .reduce(pick)
                })
                .collect()
        };
        let cap = |mut v: Vec<f64>| {
            v.sort_by(|a, b| b.total_cmp(a));
            let c = v.get(2)? * 1.3;
            (v[0] > c).then_some(c)
        };
        let hi = cap(per_bar(f64::max).into_iter().filter(|v| *v > 0.0).collect());
        let lo = cap(per_bar(f64::min)
            .into_iter()
            .filter(|v| *v < 0.0)
            .map(|v| -v)
            .collect())
        .map(|c| -c);
        (lo, hi)
    }

    /// 截頂（底）的柱子：主體畫到離上（下）緣 SPIKE_GAP，緣上 2px 一小段（中間留缺口）；上下各標最大那根的值
    fn draw_spikes(&self, ctx: &mut Canvas, scope: &Scope, hi: usize, items: &[HistogramItem]) {
        let ph = self.pane_height;
        // 截頂從這裡算起（set_min_top_px，預設 0＝圖區頂）
        let top = self.price_scale.min_top_px();
        let caps = self.spike_caps();
        let over_top = |it: &HistogramItem| self.is_spike(hi, it, caps, false);
        let over_bottom = |it: &HistogramItem| self.is_spike(hi, it, caps, true);
        let stub = |f: &dyn Fn(&HistogramItem) -> bool, y: f64| -> Vec<HistogramItem> {
            items
                .iter()
                .filter(|it| f(it))
                .map(|it| HistogramItem { y, ..it.clone() })
                .collect()
        };
        let (tops, bottoms) = (stub(&over_top, top), stub(&over_bottom, ph));
        let bs = self.time_scale.bar_spacing();
        let body: Vec<HistogramItem> = items
            .iter()
            .map(|it| HistogramItem {
                y: if over_top(it) {
                    top + SPIKE_GAP
                } else if over_bottom(it) {
                    ph - SPIKE_GAP
                } else {
                    it.y
                },
                ..it.clone()
            })
            .collect();
        let (_, base) = self.histogram_items(hi);
        for (items, base) in [(&body, base), (&tops, top + 2.0), (&bottoms, ph - 2.0)] {
            ctx.save();
            histogram::draw(
                ctx,
                scope,
                &HistogramData {
                    items,
                    bar_spacing: bs,
                    histogram_base: base,
                },
            );
            ctx.restore();
        }
    }

    /// 第 hi 組直方圖的這根要不要畫成截頂（截底）：值超過上限，而且畫出來頂到緣上
    /// （淨額線把軸撐開、整根看得到時不算）
    fn is_spike(
        &self,
        hi: usize,
        it: &HistogramItem,
        (lo, hi_cap): (Option<f64>, Option<f64>),
        down: bool,
    ) -> bool {
        let Some(v) = self.value_at(Source::Histogram(hi), it.time) else {
            return false;
        };
        if down {
            lo.is_some_and(|c| v < c) && it.y > self.pane_height - SPIKE_GAP
        } else {
            hi_cap.is_some_and(|c| v > c) && it.y < self.price_scale.min_top_px() + SPIKE_GAP
        }
    }

    /// 每根直方圖柱子佔的框
    fn histogram_boxes(&self) -> Vec<[f64; 4]> {
        let half_bar = self.time_scale.bar_spacing() * 0.4;
        (0..self.histograms.len())
            .flat_map(|hi| {
                let (items, base) = self.histogram_items(hi);
                items.into_iter().map(move |it| {
                    let (y0, y1) = (it.y.min(base), it.y.max(base));
                    [it.x - half_bar, y0, it.x + half_bar, y1]
                })
            })
            .collect()
    }

    /// 截頂的數字，畫在所有柱子和線後面（不被淨額線蓋掉），marker_text_background 有設就塗底。
    /// 標整個 pane 最大（最小）那根（spike_label_all：截到的都標），標在第一個有截到的直方圖上；往下的把字尾的 ↑ 換成 ↓
    fn draw_spike_labels(&self, ctx: &mut Canvas, scope: &Scope) {
        let caps = self.spike_caps();
        if caps == (None, None) {
            return;
        }
        let (ph, bs) = (self.pane_height, self.time_scale.bar_spacing());
        let top = self.price_scale.min_top_px();
        let bars = self.histogram_boxes();
        let suffix = self.options.spike_label.as_deref().unwrap_or("");
        let font = make_font(self.options.font_size, &self.options.font_family, None);
        let fs = self.options.font_size;
        // 上下兩邊一起記，矮圖兩邊的字才不會疊到
        let mut placed: Vec<[f64; 4]> = Vec::new();
        for (ty, down) in [
            (top + SPIKE_GAP + fs * 0.6, false),
            (ph - SPIKE_GAP - fs * 0.6, true),
        ] {
            let Some((hi, mut over)) = (0..self.histograms.len()).find_map(|hi| {
                let v: Vec<(i64, f64)> = self
                    .histogram_items(hi)
                    .0
                    .iter()
                    .filter(|it| self.is_spike(hi, it, caps, down))
                    .filter_map(|it| {
                        Some((it.time, self.value_at(Source::Histogram(hi), it.time)?))
                    })
                    .collect();
                (!v.is_empty()).then_some((hi, v))
            }) else {
                continue;
            };
            let base = self.histogram_items(hi).1;
            over.sort_by(|a, b| b.1.abs().total_cmp(&a.1.abs()));
            if !self.options.spike_label_all {
                over.truncate(1);
            }
            let sfx = if down {
                suffix.replace('↑', "↓")
            } else {
                suffix.to_string()
            };
            // 標了字的柱子佔的直條：字盡量不壓在上面（兩根緊鄰時）
            let columns: Vec<[f64; 4]> = over
                .iter()
                .map(|&(t, _)| {
                    let x = self.time_scale.index_to_coordinate_f(t as f64);
                    [x - bs / 2.0, 0.0, x + bs / 2.0, ph]
                })
                .collect();
            for (k, (t, v)) in over.into_iter().enumerate() {
                let fmt = &self.histograms[hi].options.price_format;
                let mut text = format!("{}{sfx}", fmt.format(v));
                if let Some((li, name)) = &self.options.spike_net {
                    if let Some(net) = (*li < self.lines.len())
                        .then(|| self.value_at(Source::Line(*li), t))
                        .flatten()
                    {
                        text += &format!("{name}{}", fmt.format(net));
                    }
                }
                let w = measure_text(self.measurer.as_ref(), &text, &font);
                let x = self.time_scale.index_to_coordinate_f(t as f64);
                let (right, left) = (x + bs / 2.0 + 3.0, x - bs / 2.0 - 3.0 - w);
                let sides = if right + w > self.pane_width {
                    [left.max(0.0); 2] // 兩邊都放不下（窄圖、字長）：貼左緣
                } else if left < 0.0 {
                    [right, right]
                } else {
                    [right, left]
                };
                // 比字框（1.2）多一點：剛好相等時小數誤差會被當成疊到，跳過一行
                let row = if down { -fs * 1.25 } else { fs * 1.25 };
                let rect = |x: f64, y: f64| [x, y - fs * 0.6, x + w, y + fs * 0.6];
                let crosses = |r: [f64; 4]| if down { r[1] < base } else { r[3] > base };
                let spots = [ty, ty + row, ty + 2.0 * row]
                    .into_iter()
                    .flat_map(|y| sides.map(|x| (x, y)))
                    .filter(|&(x, y)| !placed.iter().any(|&q| overlaps(rect(x, y), q)))
                    // 矮圖擠不下：值小的那根不跨 0 軸、不標（看資訊列），值最大的一定標（網站 #5249 同規則）
                    .filter(|&(x, y)| k == 0 || !crosses(rect(x, y)))
                    .collect::<Vec<_>>();
                // 先避開保留區（App 疊的圖例會蓋掉字）、留在 0 軸的同一側（買的數字跑到賣那邊會看錯）、再避開標了字的柱子、再挑壓到柱子和線最少的；都躲不掉照樣標，數字比柱子重要
                let hit =
                    |v: &[[f64; 4]], (x, y): (f64, f64)| v.iter().any(|&q| overlaps(rect(x, y), q));
                let spot = spots.into_iter().min_by_key(|&s| {
                    let r = rect(s.0, s.1);
                    (
                        hit(&self.pill_keepout, s),
                        crosses(r),
                        hit(&columns, s),
                        bars.iter().filter(|&&b| overlaps(r, b)).count() + self.series_hits(r),
                    )
                });
                let Some((tx, ty)) = spot else {
                    continue;
                };
                placed.push(rect(tx, ty));
                ctx.save();
                ctx.scale(scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
                ctx.set_font(&font);
                ctx.set_text_baseline(crate::render::TextBaseline::Middle);
                if let Some(bg) = &self.options.marker_text_background {
                    ctx.set_fill_style(bg);
                    ctx.begin_path();
                    ctx.round_rect(tx - 2.0, ty - fs / 2.0 - 2.0, w + 4.0, fs + 4.0, [3.0; 4]);
                    ctx.fill();
                }
                ctx.set_fill_style(&self.options.text_color);
                ctx.fill_text(&text, tx, ty);
                ctx.restore();
            }
        }
    }

    /// 直方圖的可見柱子和 base 的 y
    fn histogram_items(&self, hi: usize) -> (Vec<HistogramItem>, f64) {
        let h = &self.histograms[hi];
        let (Some((fv, _)), Some(scale)) = (
            self.first_value_of(Source::Histogram(hi)),
            self.scale_of(Source::Histogram(hi)),
        ) else {
            return (Vec::new(), 0.0);
        };
        let items = self
            .visible_values(Source::Histogram(hi))
            .into_iter()
            .map(|(i, v)| HistogramItem {
                time: i,
                x: self.time_scale.index_to_coordinate_f(i as f64),
                y: scale.price_to_coordinate_fast(v, fv),
                color: h
                    .colors
                    .get(i as usize)
                    .cloned()
                    .flatten()
                    .unwrap_or_else(|| h.options.color.clone()),
            })
            .collect();
        (items, scale.price_to_coordinate(h.options.base, fv))
    }

    /// 成交量的疊加價格軸：可見量的最小到最大，再併進 0（histogram base）。
    fn recalculate_volume_scale(&mut self) {
        let mut source = PriceSource {
            first_value: None,
            range: None,
            margins: None,
            base: 100.0,
            zorder: 1,
            formatter: Formatter::volume(2),
        };
        if let (Some((l, r)), Some(first), true) = (
            self.time_scale.visible_strict_range(),
            self.first_bar(),
            self.has_candles(),
        ) {
            source.first_value = Some((self.bars[first].volume, first as i64));
            let s = l.max(0) as usize;
            let e = r.min(self.bars.len() as i64 - 1);
            let mut range: Option<PriceRange> = None;
            if e >= 0 && s <= e as usize {
                for b in &self.bars[s..=(e as usize)] {
                    range = Some(match range {
                        None => PriceRange::new(b.volume, b.volume),
                        Some(r) => PriceRange::new(
                            r.min_value().min(b.volume),
                            r.max_value().max(b.volume),
                        ),
                    });
                }
            }
            let base = PriceRange::new(0.0, 0.0);
            source.range = Some(range.map_or(base, |r| r.merge(&base)));
        }
        let mut sources = vec![source];
        // 成交量軸上的線（量均線）：可見值併進範圍，順序在成交量後面
        for li in (0..self.lines.len()).filter(|&i| self.lines[i].options.volume_scale) {
            let s = Source::Line(li);
            let formatter = self.lines[li].options.price_format.clone();
            let mut range: Option<PriceRange> = None;
            if let Some((l, r)) = self.time_scale.visible_strict_range() {
                for v in (l.max(0)..=r).filter_map(|i| self.value_at(s, i)) {
                    range = Some(range.map_or(PriceRange::new(v, v), |p| {
                        PriceRange::new(p.min_value().min(v), p.max_value().max(v))
                    }));
                }
            }
            sources.push(PriceSource {
                first_value: self.first_value_of(s),
                range,
                margins: None,
                base: formatter.base(),
                zorder: sources.len() as i32 + 1,
                formatter,
            });
        }
        self.volume_scale.set_sources(sources);
        self.volume_scale.recalculate_price_range();
    }

    fn volume_items(&self, first: usize) -> Vec<HistogramItem> {
        let Some(vopts) = &self.options.volume else {
            return Vec::new();
        };
        let Some((l, r)) = self.time_scale.visible_strict_range() else {
            return Vec::new();
        };
        let n = self.bars.len() as i64;
        // visibleTimedValues（extendedRange：左右各多一根）
        let mut from = l.clamp(0, n);
        let mut to = (r + 1).clamp(0, n);
        if from > 0 && from < n {
            from -= 1;
        }
        if to > 0 && to < n {
            to += 1;
        }
        let first_value = self.bars[first].volume;
        // 量是 0 的不畫：指數、期貨後端常給 0，整排量柱縮成一條紅綠虛線（#143）
        (from..to)
            .filter(|&i| self.bars[i as usize].volume != 0.0)
            .map(|i| {
                let b = &self.bars[i as usize];
                HistogramItem {
                    time: i,
                    x: self.time_scale.index_to_coordinate_f(i as f64),
                    y: self
                        .volume_scale
                        .price_to_coordinate_fast(b.volume, first_value),
                    color: self.volume_color(vopts, i as usize),
                }
            })
            .collect()
    }

    fn volume_color(&self, v: &VolumeOptions, i: usize) -> String {
        let b = &self.bars[i];
        match &v.flat_color {
            None if Self::is_up(b) => v.up_color.clone(),
            None => v.down_color.clone(),
            Some(flat) => match i.checked_sub(1).map(|p| self.bars[p].close) {
                Some(prev) if b.close > prev => v.up_color.clone(),
                Some(prev) if b.close < prev => v.down_color.clone(),
                _ => flat.clone(),
            },
        }
    }

    fn scope_for(&self, w: f64, h: f64) -> Scope {
        let pr = self.options.pixel_ratio;
        Scope {
            bitmap_width: (w * pr).round(),
            bitmap_height: (h * pr).round(),
            horizontal_pixel_ratio: pr,
            vertical_pixel_ratio: pr,
        }
    }

    fn scope(&self) -> Scope {
        self.scope_for(self.pane_width, self.pane_height)
    }

    fn bar_color(&self, b: &Bar) -> &str {
        let o = &self.options.candlestick;
        if Self::is_up(b) {
            &o.up_color
        } else {
            &o.down_color
        }
    }

    /// SeriesPriceAxisView：最新價標籤（可見範圍內最後一根）。
    fn last_value_label(&self) -> Option<LabelData> {
        if !self.has_candles() {
            return None;
        }
        let first = self.first_bar()?;
        let first_value = self.bars[first].close;
        let (_, r) = self.time_scale.visible_strict_range()?;
        if r < 0 || self.price_scale.is_empty() {
            return None;
        }
        let idx = (r as usize).min(self.bars.len() - 1);
        let bar = &self.bars[idx];
        let o = &self.options.candlestick;
        let color = if o.price_line_color.is_empty() {
            self.bar_color(bar).to_string()
        } else {
            o.price_line_color.clone()
        };
        let (background, foreground) = contrast_colors(&color);
        let text = self.price_scale.format_price(bar.close, first_value);
        Some(LabelData {
            visible: o.last_value_visible && !text.is_empty(),
            text,
            tick_visible: self.price_scale.options().ticks_visible,
            move_text_to_invisible_tick: false,
            color: foreground,
            border_visible: false,
            separator_visible: false,
            background,
            coordinate: self.price_scale.price_to_coordinate(bar.close, first_value),
            render_coordinate: None,
            fixed_coordinate: None,
            additional_padding_top: 0.0,
            additional_padding_bottom: 0.0,
        })
    }

    /// SeriesMarkersPaneView._makeValid：可見的標記（左右各多一個），同一根往外疊
    fn marker_items(&self) -> Vec<markers::Item> {
        // 沒有 K 棒的圖（分時圖只有線）只畫得出 atPrice 的；起算值取主價格軸的（有 K 棒時就是第一根收盤）
        let (Some((l, r)), Some(fv), false) = (
            self.time_scale.visible_strict_range(),
            self.price_scale.first_value(),
            self.markers.is_empty(),
        ) else {
            return Vec::new();
        };
        let idx: Vec<i64> = self
            .markers
            .iter()
            .map(|m| self.time_scale.time_to_index(m.time, true).unwrap_or(0))
            .collect();
        let (from, to) = extended_range(&idx, l, r);
        let bs = self.time_scale.bar_spacing();
        let margin = markers::shape_margin(bs);
        let fs = self.options.font_size;
        let (mut above, mut below, mut prev) = (margin, margin, None);
        let mut out = Vec::new();
        let mut ups = Vec::new();
        for (m, &t) in self.markers[from..to].iter().zip(&idx[from..to]) {
            if prev != Some(t) {
                (above, below, prev) = (margin, margin, Some(t));
            }
            let price = match (m.position, self.bars.get(t as usize)) {
                (
                    MarkerPosition::AtPriceTop(p)
                    | MarkerPosition::AtPriceBottom(p)
                    | MarkerPosition::AtPriceMiddle(p),
                    _,
                ) => p,
                (MarkerPosition::AboveBar, Some(bar)) => bar.high,
                (MarkerPosition::BelowBar, Some(bar)) => bar.low,
                (MarkerPosition::InBar, Some(bar)) => bar.close,
                _ => continue,
            };
            let has_text = !m.text.is_empty();
            let size = markers::shape_height(bs) * m.size.max(0.0);
            let half = size / 2.0;
            let py = self.price_scale.price_to_coordinate(price, fv);
            // atPrice 不加同一根已疊的距離（ignoreOffset），但字一樣累加（pane-view.ts fillSizeAndY）
            let (y, text_y) = match m.position {
                MarkerPosition::InBar | MarkerPosition::AtPriceMiddle(_) => {
                    (py, py + half + margin + fs * 0.6)
                }
                MarkerPosition::AboveBar | MarkerPosition::AtPriceTop(_) => {
                    let at = m.position != MarkerPosition::AboveBar;
                    let y = py - half - if at { 0.0 } else { above };
                    if has_text {
                        above += fs * 1.2;
                    }
                    if !at {
                        above += size + margin;
                    }
                    (y, y - half - fs * 0.6)
                }
                MarkerPosition::BelowBar | MarkerPosition::AtPriceBottom(_) => {
                    let at = m.position != MarkerPosition::BelowBar;
                    let y = py + half + if at { 0.0 } else { below };
                    if has_text {
                        below += fs * 1.2;
                    }
                    if !at {
                        below += size + margin;
                    }
                    (y, y + half + margin + fs * 0.6)
                }
            };
            out.push(markers::Item {
                text_dx: 0.0,
                x: self.time_scale.index_to_coordinate(t),
                y,
                size,
                shape: m.shape,
                color: m.color.clone(),
                text: has_text.then(|| (m.text.clone(), text_y)),
            });
            ups.push((
                matches!(
                    m.position,
                    MarkerPosition::AboveBar | MarkerPosition::AtPriceTop(_)
                ),
                matches!(
                    m.position,
                    MarkerPosition::AboveBar | MarkerPosition::BelowBar
                ),
            ));
        }
        if self.options.marker_text_spread {
            self.spread_marker_texts(&mut out, &ups);
        }
        out
    }

    /// SeriesMarkersPrimitive.autoscaleInfo：價格軸上下留給標記的像素
    fn marker_margins(&self) -> Option<(f64, f64)> {
        if self.markers.is_empty() {
            return None;
        }
        let bs = self.time_scale.bar_spacing();
        let v = markers::shape_height(bs) * 1.5 + markers::shape_margin(bs) * 2.0;
        let has = |p| self.markers.iter().any(|m| m.position == p);
        let adjust = |side| {
            if has(side) {
                v
            } else if has(MarkerPosition::InBar) {
                (v / 2.0).ceil()
            } else {
                0.0
            }
        };
        Some((
            adjust(MarkerPosition::AboveBar),
            adjust(MarkerPosition::BelowBar),
        ))
    }

    /// 疊層：先量價分布，再膠囊（網站膠囊 z-20 在上面）
    fn render_overlay(&self) -> Vec<Prim> {
        let mut ctx = Canvas::default();
        let w = self.width - self.left_axis_width;
        let scope = self.scope_for(w, self.pane_height);
        if let Some(z) = &self.rr_zone {
            if let Some(ey) = self.series_price_to_y(z.series, z.entry) {
                let c = &self.options.candlestick;
                ctx.save();
                ctx.scale(scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
                ctx.set_global_alpha(0.12);
                for (p, color) in [(z.stop, &c.down_color), (z.target, &c.up_color)] {
                    if let Some(y) = p.and_then(|p| self.series_price_to_y(z.series, p)) {
                        ctx.set_fill_style(color);
                        ctx.fill_rect(0.0, ey.min(y), w, (y - ey).abs());
                    }
                }
                ctx.restore();
            }
        }
        if let (Some(va), Some(fv), false) = (
            &self.value_area,
            self.price_scale.first_value(),
            self.price_scale.is_empty(),
        ) {
            let a = self.price_scale.price_to_coordinate(va.high, fv);
            let b = self.price_scale.price_to_coordinate(va.low, fv);
            if let Some((top, bottom)) = value_area_rows(a, b, self.pane_height) {
                ctx.save();
                ctx.scale(scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
                ctx.set_fill_style(&va.color);
                ctx.fill_rect(0.0, top, self.pane_width, bottom - top);
                ctx.restore();
            }
        }
        if let (Some(vp), Some(fv), false) = (
            &self.volume_profile,
            self.price_scale.first_value(),
            self.price_scale.is_empty(),
        ) {
            let ys: Vec<Option<f64>> = vp
                .levels
                .iter()
                .map(|l| Some(self.price_scale.price_to_coordinate(l.price, fv)))
                .collect();
            volume_profile::draw_styled(
                &mut ctx,
                &scope,
                vp,
                &ys,
                w,
                self.pane_width,
                self.pane_height,
                self.vp_left,
                volume_profile::VpStyle {
                    width_ratio: self.vp_width_ratio,
                    value_area: self
                        .value_area
                        .as_ref()
                        .filter(|_| self.vp_dim_outside)
                        .map(|va| (va.high, va.low)),
                    delta: self.vp_delta,
                },
            );
        }
        // 時間點的直線畫在交易線的框底下（框有底色，蓋住直線，按鈕不會被線切過）；字框在最上面
        self.draw_time_marks(&mut ctx, &scope, false);
        if !self.trade_lines.is_empty() {
            trade_lines::draw_styled(
                &mut ctx,
                &scope,
                &self.trade_lines,
                &self.trade_line_styles,
                &self.place_trade_lines(),
                self.pane_width,
                &self.trade_surface,
            );
        }
        self.draw_time_marks(&mut ctx, &scope, true);
        if let (Some((left, top)), Some((_, color))) = (self.axis_plus_box(), &self.axis_plus) {
            ctx.save();
            ctx.scale(scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
            ctx.begin_path();
            ctx.round_rect(left, top, AXIS_PLUS, AXIS_PLUS, [4.0; 4]);
            ctx.set_fill_style(color);
            ctx.fill();
            ctx.set_font(&make_font(13.0, axis_pills::MONO_FONT, None));
            ctx.set_text_align(TextAlign::Center);
            ctx.set_text_baseline(TextBaseline::Middle);
            ctx.set_fill_style(axis_pills::text_color(color));
            ctx.fill_text("+", left + AXIS_PLUS / 2.0, top + AXIS_PLUS / 2.0);
            ctx.restore();
        }
        // 字畫在交易線上面：進場線穿過報酬風險比那顆時，字不會被線劃掉
        if let Some(z) = &self.rr_zone {
            if let Some(ey) = self.series_price_to_y(z.series, z.entry) {
                ctx.save();
                ctx.scale(scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
                self.draw_rr_labels(&mut ctx, z, ey);
                ctx.restore();
            }
        }
        ctx.prims.extend(self.render_pills());
        ctx.prims
    }

    /// 每個時間點：線的 x、字框（左、寬、上緣；沒有字就沒有）
    fn place_time_marks(&self) -> Vec<(f64, Option<TagBox>)> {
        let font = make_font(11.0, axis_pills::MONO_FONT, None);
        // 排好的字框：(左, 右, 第幾排)
        let mut placed: Vec<(f64, f64, usize)> = Vec::new();
        (self.time_marks.iter())
            .filter_map(|m| {
                let last = self.time_scale.time_to_index(m.time, true)?;
                let past_end = (self.time_scale.index_to_time(last))
                    .is_some_and(|t| m.time.timestamp() > t.timestamp());
                let x = (self.time_scale)
                    .index_to_coordinate(last + past_end as i64)
                    .floor()
                    + 0.5;
                if m.text.is_empty() {
                    return Some((x, None));
                }
                let w = measure_text(self.measurer.as_ref(), &m.text, &font) + 12.0;
                // 字框以線為中心，夾在圖區裡
                let left = (x - w / 2.0).clamp(4.0, (self.pane_width - 4.0 - w).max(4.0));
                let row = (0..)
                    .find(|r| {
                        !placed
                            .iter()
                            .any(|p| p.2 == *r && left < p.1 + 4.0 && p.0 < left + w + 4.0)
                    })
                    .unwrap_or(0);
                placed.push((left, left + w, row));
                Some((x, Some((left, w, 4.0 + row as f64 * (TIME_MARK_H + 2.0)))))
            })
            .collect()
    }

    /// `tags` false＝只畫直線，true＝只畫字框
    fn draw_time_marks(&self, ctx: &mut Canvas, scope: &Scope, tags: bool) {
        let font = make_font(11.0, axis_pills::MONO_FONT, None);
        ctx.save();
        ctx.scale(scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
        ctx.set_font(&font);
        ctx.set_text_align(TextAlign::Center);
        ctx.set_text_baseline(TextBaseline::Middle);
        ctx.set_line_width(1.0);
        for (m, (x, tag)) in self.time_marks.iter().zip(self.place_time_marks()) {
            if !tags {
                ctx.set_stroke_style(&m.color);
                ctx.set_line_dash(vec![4.0, 3.0]);
                ctx.begin_path();
                ctx.move_to(x, 0.0);
                ctx.line_to(x, self.pane_height);
                ctx.stroke();
                continue;
            }
            let Some((left, w, top)) = tag else {
                continue;
            };
            ctx.begin_path();
            ctx.round_rect(left, top, w, TIME_MARK_H, [4.0; 4]);
            ctx.set_fill_style(&m.color);
            ctx.fill();
            ctx.set_fill_style(axis_pills::text_color(&m.color));
            ctx.fill_text(&m.text, left + w / 2.0, top + TIME_MARK_H / 2.0);
        }
        ctx.restore();
    }

    /// 在已經 scale 成 CSS 像素的 ctx 上畫風險報酬區的字（`ey` 是進場價的 y）
    fn draw_rr_labels(&self, ctx: &mut Canvas, z: &RrZone, ey: f64) {
        const X: f64 = 8.0;
        let l = &self.rr_labels;
        let c = &self.options.candlestick;
        let font = make_font(11.0, axis_pills::MONO_FONT, Some("600"));
        ctx.set_font(&font);
        ctx.set_text_align(TextAlign::Left);
        ctx.set_text_baseline(TextBaseline::Middle);
        for (price, text, color) in [
            (z.stop, &l.stop, &c.down_color),
            (z.target, &l.target, &c.up_color),
        ] {
            let Some(y) = price.and_then(|p| self.series_price_to_y(z.series, p)) else {
                continue;
            };
            // 只看畫面裡看得到的那一段：停利在畫面外時，字放在看得到的那段中間，不會跟著跑出去
            let (a, b) = (
                y.clamp(0.0, self.pane_height),
                ey.clamp(0.0, self.pane_height),
            );
            if !text.is_empty() && (a - b).abs() >= 14.0 {
                ctx.set_fill_style(color);
                ctx.fill_text(text, X, (a + b) / 2.0);
            }
        }
        if !l.ratio.is_empty() && (0.0..=self.pane_height).contains(&ey) {
            // 壓在進場線上的小框：深底白字，深淺色主題都看得到
            let w = measure_text(self.measurer.as_ref(), &l.ratio, &font) + 12.0;
            ctx.begin_path();
            ctx.round_rect(X, ey - 9.0, w, 18.0, [4.0; 4]);
            ctx.set_fill_style("rgba(0, 0, 0, 0.85)");
            ctx.fill();
            ctx.set_fill_style("#ffffff");
            ctx.fill_text(&l.ratio, X + 6.0, ey);
        }
    }

    /// 價格軸膠囊：值取畫面最右邊那根（valueAtVisibleRight），照數列自己的價格軸換 y（網站 series.priceToCoordinate），
    /// 左右兩邊各自去重疊後畫（網站先左後右）
    fn render_pills(&self) -> Vec<Prim> {
        let mut ctx = Canvas::default();
        let w = self.width - self.left_axis_width;
        let scope = self.scope_for(w, self.pane_height);
        for left in [true, false] {
            let (pills, mut dropped) = self.split_pills(left);
            let edge = left.then_some(-self.left_axis_width);
            axis_pills::draw_sized(
                &mut ctx,
                &scope,
                w,
                edge,
                &pills,
                self.measurer.as_ref(),
                self.options.pill_font_size,
            );
            if !self.options.dropped_pills_in_pane || self.options.hide_dropped_pills {
                dropped.clear();
            }
            if !left && self.pane_pill_column == 0.0 {
                dropped.extend(self.position_pills(&self.pane_pills, false));
            }
            if !dropped.is_empty() {
                axis_pills::de_overlap(&mut dropped, self.pill_top(), self.price_area_bottom());
                // 圖區矮到上下也疊不下：每顆夾回圖區裡，放好的當標記，下一顆往左讓開（並排）
                let (lo, hi) = (
                    self.pill_top() + axis_pills::MIN_GAP / 2.0,
                    self.price_area_bottom() - axis_pills::MIN_GAP / 2.0,
                );
                for p in &mut dropped {
                    p.y = p.y.min(hi).max(lo);
                }
                let mut marks = if left {
                    Vec::new()
                } else {
                    let mut m = self.marker_boxes();
                    m.extend(self.place_trade_lines().iter().map(|p| p.rect()));
                    m
                };
                // 左軸的貼著左緣（蓋到的是最舊的幾根），右軸的往左讓開最新幾根
                for p in &dropped {
                    let right = if left {
                        0.0
                    } else {
                        let r = self.in_pane_pill_right(p, &marks);
                        let w = axis_pills::pill_width_sized(
                            &p.label,
                            &p.text,
                            p.emphasis,
                            self.options.pill_font_size,
                            self.measurer.as_ref(),
                        );
                        let half = axis_pills::PILL_H / 2.0;
                        marks.push([r - w, p.y - half, r, p.y + half]);
                        r + axis_pills::RIGHT_INSET
                    };
                    axis_pills::draw_sized(
                        &mut ctx,
                        &scope,
                        right,
                        left.then_some(0.0),
                        std::slice::from_ref(p),
                        self.measurer.as_ref(),
                        self.options.pill_font_size,
                    );
                }
            }
        }
        if self.pane_pill_column > 0.0 {
            self.draw_pill_column(&mut ctx, &scope);
        }
        ctx.prims
    }

    /// 膠囊最高到哪（圖區座標）：上緣留給資訊列的（set_min_top_px）不放
    fn pill_top(&self) -> f64 {
        self.price_scale.min_top_px()
    }

    /// y 的刻度字有沒有被膠囊蓋到（上下差不到半顆膠囊加半個字高；蓋到的不畫）
    fn pill_covers(&self, pills: &[Pill], y: f64) -> bool {
        let reach = axis_pills::PILL_H / 2.0 + self.options.font_size / 2.0;
        pills.iter().any(|p| (p.y - y).abs() < reach)
    }

    /// 要畫的膠囊（已去重疊）：照 pills_in_axis 拿掉放不下的標題、照 pills_min_ticks 從後面拿掉膠囊
    fn placed_pills(&self, left: bool) -> Vec<Pill> {
        self.split_pills(left).0
    }

    /// (要畫在價格軸的膠囊, pills_min_ticks 拿掉的膠囊（標題沒清、還沒去重疊）)
    fn split_pills(&self, left: bool) -> (Vec<Pill>, Vec<Pill>) {
        let src = if left {
            &self.left_axis_pills
        } else {
            &self.axis_pills
        };
        let mut pills = self.position_pills(src, left);
        let orig = pills.clone();
        if self.options.pills_in_axis {
            let room = self.axis_width(left) - axis_pills::RIGHT_INSET;
            for p in &mut pills {
                let w = axis_pills::pill_width_sized(
                    &p.label,
                    &p.text,
                    p.emphasis,
                    self.options.pill_font_size,
                    self.measurer.as_ref(),
                );
                if w > room {
                    p.label.clear();
                }
            }
        }
        let mut shown = pills.clone();
        axis_pills::de_overlap(&mut shown, self.pill_top(), self.price_area_bottom());
        let want = self.options.pills_min_ticks;
        let alternate = self.options.pills_keep_alternate_ticks;
        // 兩個都沒開時 crowded 一定是 false，刻度就不算了：marks() 每格都在排刻度字，拿掉這個判斷重畫慢約一成
        // （結果一樣，突變檢查抓不出差別）
        let marks = if want > 0 || alternate {
            self.axis_scale(left).marks()
        } else {
            Vec::new()
        };
        let crowded = |ps: &[Pill]| {
            let h: Vec<bool> = marks
                .iter()
                .map(|m| self.pill_covers(ps, m.coord))
                .collect();
            h.iter().filter(|&&x| !x).count() < want.min(marks.len())
                || (alternate && h.windows(2).any(|w| w[0] && w[1]))
        };
        // 圖區矮、膠囊上下排不下（手機三率 3 顆要 57px，那格只有 50 多）：不然會被推出圖區頂切掉一半。
        // 拿掉的畫在圖區裡，所以只在 dropped_pills_in_pane 開著時這樣做，不然就不見了
        let span = self.price_area_bottom() - self.pill_top() - axis_pills::MIN_GAP;
        let squeezed = |ps: &[Pill]| {
            self.options.dropped_pills_in_pane
                && ps.len() > 1
                && (ps.len() - 1) as f64 * axis_pills::MIN_GAP > span
        };
        while !pills.is_empty() && (crowded(&shown) || squeezed(&shown)) {
            pills.pop();
            shown = pills.clone();
            axis_pills::de_overlap(&mut shown, self.pill_top(), self.price_area_bottom());
        }
        (shown, orig[pills.len()..].to_vec())
    }

    fn position_pills(&self, pills: &[AxisPill], left: bool) -> Vec<Pill> {
        if pills.is_empty() || self.time_scale.is_empty() {
            return Vec::new();
        }
        let Some(first) = self.first_bar() else {
            return Vec::new();
        };
        let last = if self.has_candles() {
            self.bars.len()
        } else {
            self.n_points()
        } - 1;
        // 右緣在資料前面時網站拿最後一根（找不到「時間 ≤ 右緣」的就用最後一筆）
        let idx = match self.time_scale.visible_strict_range() {
            Some((_, r)) if r >= 0 => (r as usize).min(last),
            _ => last,
        };
        pills
            .iter()
            .filter_map(|p| {
                let (v, scale, first_value) = match p.value {
                    PillValue::Line(i) | PillValue::LineLast(i) => {
                        let vals = &self.lines.get(i)?.values;
                        let end = vals.len().checked_sub(1)?;
                        let end = match p.value {
                            PillValue::Line(_) => idx.min(end),
                            _ => end,
                        };
                        let v = vals[..=end]
                            .iter()
                            .rev()
                            .find_map(|v| *v)
                            .or_else(|| vals.iter().rev().find_map(|v| *v))?;
                        let s = Source::Line(i);
                        // 畫面上沒有這條線的值（右緣在暖機期）時沒有 firstValue，只有百分比模式會用到，拿 v 頂
                        let fv = self.first_value_of(s).map_or(v, |f| f.0);
                        (v, self.scale_of(s)?, fv)
                    }
                    PillValue::Close => (
                        self.bars.get(idx)?.close,
                        &self.price_scale,
                        self.bars.get(first)?.close,
                    ),
                    // 固定價位照膠囊那邊的軸；副圖 pane 沒有 K 棒：用價格軸最左邊那條數列的第一個值（只有百分比模式用得到）
                    PillValue::Fixed(v) => {
                        let scale = self.axis_scale(left);
                        let fv = if self.has_candles() && !left {
                            self.bars[first].close
                        } else {
                            scale.first_value()?
                        };
                        (v, scale, fv)
                    }
                };
                if scale.is_empty() {
                    return None;
                }
                let y = scale.price_to_coordinate(v, first_value);
                (v.is_finite() && y.is_finite()).then(|| Pill {
                    y,
                    label: p.label.clone(),
                    text: p
                        .format
                        .as_ref()
                        .map_or_else(|| axis_pills::format_price(v), |f| f.format(v)),
                    color: self.paint(&p.color),
                    emphasis: p.emphasis,
                    outline_on: p.outline_on.clone(),
                    ink: self.painted(&self.text_paint, &p.color),
                })
            })
            .collect()
    }

    /// Series.lastValueData（直方圖、線）：global＝整條最後一個值（價格線），否則畫面右緣往左最近的值（標籤）。
    /// 回 (值, y, 顏色)
    fn series_last_value(&self, s: Source, global: bool) -> Option<(f64, f64, String)> {
        if self.time_scale.is_empty() || self.scale_of(s)?.is_empty() {
            return None;
        }
        let (_, r) = self.time_scale.visible_strict_range()?;
        let (fv, _) = self.first_value_of(s)?;
        let n = self.n_points().min(self.values_of(s).len()) as i64;
        let end = if global { n - 1 } else { r.min(n - 1) };
        let i = (0..=end).rev().find(|&i| self.value_at(s, i).is_some())?;
        let v = self.value_at(s, i)?;
        let color = match s {
            Source::Histogram(hi) => {
                let h = &self.histograms[hi];
                h.colors
                    .get(i as usize)
                    .cloned()
                    .flatten()
                    .unwrap_or_else(|| h.options.color.clone())
            }
            Source::Line(li) => self.paint(self.lines[li].options.bar_color(v)),
            _ => return None,
        };
        Some((v, self.scale_of(s)?.price_to_coordinate(v, fv), color))
    }

    /// (最新值標籤, 價格線) 開了沒、格式、標題
    fn series_last_value_options(&self, s: Source) -> Option<(bool, bool, &Formatter, &str)> {
        match s {
            Source::Histogram(i) => {
                let o = &self.histograms[i].options;
                Some((
                    o.last_value_visible,
                    o.price_line_visible,
                    &o.price_format,
                    &o.title,
                ))
            }
            Source::Line(i) => {
                let o = &self.lines[i].options;
                Some((
                    o.last_value_visible,
                    o.price_line_visible,
                    &o.price_format,
                    &o.title,
                ))
            }
            _ => None,
        }
    }

    /// SeriesPriceAxisView（直方圖、線）：(價格軸的最新值, 圖區的標題)
    fn series_last_value_label(&self, s: Source) -> Option<(LabelData, LabelData)> {
        let (visible, _, formatter, title) = self.series_last_value_options(s)?;
        let (v, y, color) = self.series_last_value(s, false)?;
        let (background, foreground) = contrast_colors(&color);
        let text = if visible {
            formatter.format(v)
        } else {
            String::new()
        };
        let axis = LabelData {
            visible: visible && !text.is_empty(),
            text,
            tick_visible: self.price_scale.options().ticks_visible,
            move_text_to_invisible_tick: false,
            color: foreground,
            border_visible: false,
            separator_visible: false,
            background,
            coordinate: y,
            render_coordinate: None,
            fixed_coordinate: None,
            additional_padding_top: 0.0,
            additional_padding_bottom: 0.0,
        };
        let pane = LabelData {
            text: title.to_string(),
            visible: !title.is_empty(),
            tick_visible: false,
            move_text_to_invisible_tick: true,
            border_visible: true,
            separator_visible: true,
            ..axis.clone()
        };
        Some((axis, pane))
    }

    /// SeriesPriceLinePaneView（直方圖、線）：priceLineSource LastBar、寬 1、虛線（預設）
    fn draw_series_price_line(&self, ctx: &mut Canvas, scope: &Scope, s: Source) {
        if !self.series_last_value_options(s).is_some_and(|o| o.1) {
            return;
        }
        if let Some((_, y, color)) = self.series_last_value(s, true) {
            horizontal_line::draw(
                ctx,
                scope,
                &HorizontalLineData {
                    y,
                    color: &color,
                    line_width: 1.0,
                    line_style: LineStyle::Dashed,
                },
            );
        }
    }

    /// CustomPriceLinePaneView：掛在 s 上的價格線
    fn draw_price_lines(&self, ctx: &mut Canvas, scope: &Scope, s: Source) {
        for l in self
            .price_lines
            .iter()
            .filter(|l| l.line_visible && l.series == s)
        {
            if let Some(y) = self.price_line_y(l) {
                horizontal_line::draw(
                    ctx,
                    scope,
                    &HorizontalLineData {
                        y,
                        color: &l.color,
                        line_width: l.line_width,
                        line_style: l.line_style,
                    },
                );
            }
        }
    }

    /// 掛在 s 上的價格線命中（CustomPriceLinePaneView.hitTest）
    /// 掛在這個數列的價格線命中：自訂價格線，加上直方圖、線自己的價格線（SeriesPriceLinePaneView，線寬 1；K 棒的另外算）
    fn price_line_hits(&self, s: Source, y: f64) -> Vec<crate::hit_test::Candidate> {
        let own = self
            .series_last_value_options(s)
            .filter(|o| o.1)
            .and_then(|_| self.series_last_value(s, true))
            .and_then(|(_, ly, _)| crate::hit_test::horizontal_line(ly, y, 1.0));
        self.price_lines
            .iter()
            .filter(|l| l.line_visible && l.series == s)
            .filter_map(|l| {
                self.price_line_y(l)
                    .and_then(|ly| crate::hit_test::horizontal_line(ly, y, l.line_width))
            })
            .chain(own)
            .collect()
    }

    /// CustomPriceLine.yCoord
    fn price_line_y(&self, l: &PriceLine) -> Option<f64> {
        let fv = self.series_first_value(l.series)?;
        let scale = self.scale_of(l.series)?;
        if self.time_scale.is_empty() || scale.is_empty() {
            return None;
        }
        Some(scale.price_to_coordinate(l.price, fv))
    }

    /// CustomPriceLinePriceAxisView：每條價格線的（掛的數列, 價格軸標籤, 圖區標籤＝標題）
    fn price_line_labels(&self) -> Vec<(Source, LabelData, LabelData)> {
        self.price_lines
            .iter()
            .map(|l| {
                let y = self.price_line_y(l);
                let first_value = self.series_first_value(l.series);
                let visible = l.axis_label_visible && y.is_some();
                let (background, foreground) = contrast_colors(if l.axis_label_color.is_empty() {
                    &l.color
                } else {
                    &l.axis_label_color
                });
                let color = if l.axis_label_text_color.is_empty() {
                    foreground
                } else {
                    l.axis_label_text_color.clone()
                };
                let axis = LabelData {
                    text: match (visible, first_value) {
                        (true, Some(fv)) => self
                            .scale_of(l.series)
                            .map_or(String::new(), |sc| sc.format_price(l.price, fv)),
                        _ => String::new(),
                    },
                    visible,
                    tick_visible: self.price_scale.options().ticks_visible,
                    move_text_to_invisible_tick: false,
                    color,
                    border_visible: false,
                    separator_visible: false,
                    background,
                    coordinate: y.unwrap_or(0.0),
                    render_coordinate: None,
                    fixed_coordinate: None,
                    additional_padding_top: 0.0,
                    additional_padding_bottom: 0.0,
                };
                let pane = LabelData {
                    text: l.title.clone(),
                    visible: visible && !l.title.is_empty(),
                    tick_visible: false,
                    move_text_to_invisible_tick: true,
                    border_visible: true,
                    separator_visible: true,
                    ..axis.clone()
                };
                (l.series, axis, pane)
            })
            .collect()
    }

    /// 看得到的價格軸標籤（最新價、價格線，順序同 lightweight-charts）和對應的圖區標籤，排好防重疊。
    /// 中心是第一個數列的第一個標籤（看不到也算，PriceAxisWidget._alignLabels）。
    /// left：左軸（只有掛左軸的數列）；右軸還帶 K 棒、成交量和疊加價格軸上的（defaultVisiblePriceScale）
    /// 圖區標籤帶著它的數列（畫的順序照數列）
    fn aligned_labels(
        &self,
        o: &RendererOptions,
        left: bool,
    ) -> (Vec<LabelData>, Vec<(Source, LabelData)>) {
        let last = if left { None } else { self.last_value_label() };
        let on_side = |s: &Source| self.on_left_scale(*s) == left;
        let series: Vec<(Source, LabelData, LabelData)> = (0..self.histograms.len())
            .map(Source::Histogram)
            .chain((0..self.lines.len()).map(Source::Line))
            .filter(on_side)
            .filter_map(|s| self.series_last_value_label(s).map(|(a, p)| (s, a, p)))
            .collect();
        let price_lines = self.price_line_labels();
        // 第一個數列的最新值標籤當中心（看不到的也算）
        let center = last
            .as_ref()
            .or(if self.has_candles() && !left {
                None
            } else {
                series.first().map(|(_, a, _)| a)
            })
            .map_or(self.pane_height / 2.0, |l| l.coordinate);
        let mut axis = Vec::new();
        let mut pane = Vec::new();
        if let Some(l) = last.filter(|l| l.visible) {
            // 數列自己的標題（series title）沒搬，圖區標籤不畫
            pane.push((
                Source::Candles,
                LabelData {
                    visible: false,
                    ..l.clone()
                },
            ));
            axis.push(l);
        }
        // 每個數列：自己的最新值，再接掛在它上面的價格線（Series.priceAxisViews 的順序）
        let lines_of =
            |s: Source, axis: &mut Vec<LabelData>, pane: &mut Vec<(Source, LabelData)>| {
                for (_, a, p) in price_lines.iter().filter(|(o, a, _)| *o == s && a.visible) {
                    axis.push(a.clone());
                    pane.push((s, p.clone()));
                }
            };
        if !left {
            lines_of(Source::Candles, &mut axis, &mut pane);
            lines_of(Source::Volume, &mut axis, &mut pane);
        }
        // 只有標題的也參與防重疊（高度取兩個標籤較高的，字級一樣所以等高），價格軸那個不畫
        let mut axis_visible: Vec<bool> = axis.iter().map(|l| l.visible).collect();
        let mut series = series.into_iter().peekable();
        for s in (0..self.histograms.len())
            .map(Source::Histogram)
            .chain((0..self.lines.len()).map(Source::Line))
            .filter(on_side)
        {
            if let Some((_, a, p)) = series.next_if(|(o, _, _)| *o == s) {
                if a.visible || p.visible {
                    axis_visible.push(a.visible);
                    axis.push(LabelData { visible: true, ..a });
                    pane.push((s, p));
                }
            }
            let n = axis.len();
            lines_of(s, &mut axis, &mut pane);
            axis_visible.extend(axis[n..].iter().map(|l| l.visible));
        }
        if self.axis_scale(left).options().align_labels {
            self.align_labels(&mut axis, center, o);
        }
        for ((a, (_, p)), v) in axis.iter_mut().zip(pane.iter_mut()).zip(axis_visible) {
            p.render_coordinate = a.render_coordinate;
            a.visible = v;
        }
        (axis, pane)
    }

    /// 圖區的價格線標題（PanePriceAxisView），主層和上層都畫；照數列畫的順序（命中的最後），
    /// 左軸數列的貼圖區左邊
    fn draw_pane_labels(&self, ctx: &mut Canvas, scope: &Scope) {
        let o = self.renderer_options();
        let mut all: Vec<(Source, LabelData, bool)> = [true, false]
            .into_iter()
            .flat_map(|left| {
                self.aligned_labels(&o, left)
                    .1
                    .into_iter()
                    .map(move |(s, l)| (s, l, left))
            })
            .filter(|(_, l, _)| l.visible)
            .collect();
        let order = self.rendering_order();
        all.sort_by_key(|(s, _, _)| order.iter().position(|o| o == s));
        for (_, l, left) in &all {
            price_axis_view::draw(
                ctx,
                scope,
                self.pane_width,
                &o,
                self.measurer.as_ref(),
                l,
                if *left {
                    TextAlign::Left
                } else {
                    TextAlign::Right
                },
            );
        }
    }

    fn renderer_options(&self) -> RendererOptions {
        RendererOptions::new(
            self.options.font_size,
            &self.options.font_family,
            &self.options.text_color,
            &self.options.background,
        )
    }

    /// PriceAxisWidget._alignLabels＋_fixLabelOverlap＋recalculateOverlapping
    fn align_labels(&self, labels: &mut [LabelData], center: f64, o: &RendererOptions) {
        let h = self.pane_height;
        let mut top: Vec<usize> = (0..labels.len())
            .filter(|&i| labels[i].coordinate <= center)
            .collect();
        let mut bottom: Vec<usize> = (0..labels.len())
            .filter(|&i| labels[i].coordinate > center)
            .collect();
        top.sort_by(|&a, &b| labels[b].coordinate.total_cmp(&labels[a].coordinate));
        if !top.is_empty() && !bottom.is_empty() {
            bottom.push(top[0]);
        }
        bottom.sort_by(|&a, &b| labels[a].coordinate.total_cmp(&labels[b].coordinate));
        for l in labels.iter_mut() {
            let half = (l.height(o) / 2.0).floor();
            let c = l.coordinate;
            if c > -half && c < half {
                l.render_coordinate = Some(half);
            }
            if c > h - half && c < h + half {
                l.render_coordinate = Some(h - half);
            }
        }
        recalculate_overlapping(labels, &top, 1.0, h, o);
        recalculate_overlapping(labels, &bottom, -1.0, h, o);
    }

    /// 時間軸（主畫布）：背景、上邊線、刻度文字（權重最大的用粗體）。`height` 是時間軸高。
    fn render_time_axis(&mut self, height: f64) -> Vec<Prim> {
        // 不畫時間軸（高度 0）：lightweight-charts 畫布大小 0 就不畫
        if height == 0.0 {
            return Vec::new();
        }
        let scope = self.scope_for(self.pane_width, height);
        let ts_opts = self.time_scale.options().clone();
        let fs = self.options.font_size;
        let (border_size, tick_length, padding_top) = (1.0, 5.0, 3.0 * fs / 12.0);
        let mut ctx = Canvas::default();

        ctx.save();
        ctx.set_fill_style(&self.options.background);
        ctx.fill_rect(0.0, 0.0, scope.bitmap_width, scope.bitmap_height);
        ctx.restore();
        if ts_opts.border_visible {
            ctx.set_fill_style(&ts_opts.border_color);
            let b = 1f64.max((border_size * scope.vertical_pixel_ratio).floor());
            ctx.fill_rect(0.0, 0.0, scope.bitmap_width, b);
        }

        let marks = self.time_scale.marks();
        if marks.is_empty() {
            return ctx.prims;
        }
        // HorzScaleBehaviorTime.maxTickMarkWeight
        let mut max_weight = marks
            .iter()
            .map(|m| m.weight)
            .fold(marks[0].weight, u32::max);
        if max_weight > weight::HOUR1 && max_weight < weight::DAY {
            max_weight = weight::HOUR1;
        }
        if ts_opts.border_visible && ts_opts.ticks_visible {
            unimplemented!("時間軸刻度短線（ticksVisible）還沒搬");
        }
        let y_text = border_size + tick_length + padding_top + fs / 2.0;
        let font = make_font(fs, &self.options.font_family, None);
        let bold = make_font(fs, &self.options.font_family, Some("bold"));
        let width = self.pane_width;
        let inside = self.options.time_labels_inside;
        let align = |m: &crate::model::time_scale::TimeMark, font: &str| -> f64 {
            if !m.need_align_coordinate && !inside {
                return m.coord;
            }
            let w = measure_text(self.measurer.as_ref(), &m.label, font);
            let left = (m.coord - w / 2.0).floor() + 0.5;
            if left < 0.0 {
                m.coord + left.abs()
            } else if left + w > width {
                m.coord - (width - (left + w)).abs()
            } else {
                m.coord
            }
        };
        ctx.save();
        ctx.scale(scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
        ctx.set_text_align(TextAlign::Center);
        ctx.set_text_baseline(TextBaseline::Middle);
        ctx.set_fill_style(&self.options.text_color);
        ctx.set_font(&font);
        for m in marks.iter().filter(|m| m.weight < max_weight) {
            ctx.fill_text(&m.label, align(m, &font), y_text);
        }
        let font = if ts_opts.allow_bold_labels && !ts_opts.uniform_tick_marks {
            bold
        } else {
            font
        };
        ctx.set_font(&font);
        for m in marks.iter().filter(|m| m.weight >= max_weight) {
            ctx.fill_text(&m.label, align(m, &font), y_text);
        }
        ctx.restore();
        ctx.prims
    }

    /// 價格軸（主畫布）：背景、邊線、刻度文字、最新價標籤。`width` 是價格軸寬。
    /// 價格軸（PriceAxisWidget）；左軸是鏡像：框線在右緣、字靠右、標籤往左凸
    fn render_price_axis(&mut self, left: bool) -> Vec<Prim> {
        let width = self.axis_width(left);
        if left && width == 0.0 {
            return Vec::new();
        }
        self.recalculate_price_scale();
        let scope = self.scope_for(width, self.pane_height);
        let o = self.renderer_options();
        let ps_opts = self.axis_scale(left).options().clone();
        let mut ctx = Canvas::default();

        let (labels, _) = self.aligned_labels(&o, left);

        ctx.save();
        ctx.set_fill_style(&self.options.background);
        ctx.fill_rect(0.0, 0.0, scope.bitmap_width, scope.bitmap_height);
        ctx.restore();
        if ps_opts.border_visible {
            ctx.save();
            ctx.set_fill_style(&ps_opts.border_color);
            let border = 1f64.max((o.border_size * scope.horizontal_pixel_ratio).floor());
            let x = if left {
                scope.bitmap_width - border
            } else {
                0.0
            };
            ctx.fill_rect(x, 0.0, border, scope.bitmap_height);
            ctx.restore();
        }

        let marks = self.axis_scale(left).marks();
        let tick_left_x = if left { width - o.tick_length } else { 0.0 };
        if ps_opts.border_visible && ps_opts.ticks_visible {
            unimplemented!("價格軸刻度短線（ticksVisible）還沒搬");
        }
        ctx.save();
        ctx.scale(scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
        ctx.set_font(&o.font);
        ctx.set_fill_style(
            ps_opts
                .text_color
                .as_deref()
                .unwrap_or(&self.options.text_color),
        );
        ctx.set_text_align(axis_label_align(left));
        ctx.set_text_baseline(TextBaseline::Middle);
        let text_left_x = crate::helpers::js::round(if left {
            tick_left_x - o.padding_inner
        } else {
            tick_left_x + o.tick_length + o.padding_inner
        });
        // 膠囊比刻度字窄，疊在上面會露出半截字（「40000.」）：跟膠囊上下重疊的刻度字不畫（App 自己加的，網站是疊著）
        let pills = self.placed_pills(left);
        let half = o.font_size / 2.0;
        // 單位那行：離上緣 2px；刻度字跟它疊到（差不到一個字高）就不畫
        let unit_y = half + 2.0;
        if !ps_opts.unit.is_empty() {
            ctx.fill_text(&ps_opts.unit, text_left_x, unit_y);
        }
        for m in marks.iter().rev() {
            if self.pill_covers(&pills, m.coord) {
                continue;
            }
            if !ps_opts.unit.is_empty() && (m.coord - unit_y).abs() < o.font_size {
                continue;
            }
            let y = if self.options.price_labels_inside && self.pane_height > 2.0 * half {
                m.coord.clamp(half, self.pane_height - half)
            } else {
                m.coord
            };
            let corr = y_mid_correction(self.measurer.as_ref(), &m.label, &o.font);
            ctx.fill_text(&m.label, text_left_x, y + corr);
        }
        ctx.restore();

        for l in &labels {
            if l.visible {
                price_axis_view::draw(
                    &mut ctx,
                    &scope,
                    width,
                    &o,
                    self.measurer.as_ref(),
                    l,
                    axis_label_align(left),
                );
            }
        }
        ctx.prims
    }

    /// 圖區（主畫布）：背景、格線、K 棒、最新價線。
    /// K 棒的可見項目（visibleTimedValues，不含左右延伸）和第一個的索引
    fn candle_items(&self, first: usize) -> (Vec<CandlestickItem>, usize) {
        let first_value = self.bars[first].close;
        let (l, r) = self.time_scale.visible_strict_range().unwrap();
        let from = (l.max(0) as usize).min(self.bars.len());
        let to = ((r + 1).max(0) as usize).min(self.bars.len());
        let opts = &self.options.candlestick;
        let pick = |up: bool, a: &String, b: &String| if up { a.clone() } else { b.clone() };
        let items = (from..to)
            .map(|i| {
                let b = &self.bars[i];
                let up = Self::is_up(b);
                let y = |p: f64| self.price_scale.price_to_coordinate_fast(p, first_value);
                CandlestickItem {
                    x: self.time_scale.index_to_coordinate_f(i as f64),
                    open_y: y(b.open),
                    high_y: y(b.high),
                    low_y: y(b.low),
                    close_y: y(b.close),
                    bar_color: pick(up, &opts.up_color, &opts.down_color),
                    border_color: pick(up, &opts.border_up_color, &opts.border_down_color),
                    wick_color: pick(up, &opts.wick_up_color, &opts.wick_down_color),
                }
            })
            .collect();
        (items, from)
    }

    /// 最新價線（SeriesPriceLinePaneView）：(y, 顏色)；沒開就是 None
    fn price_line(&self, first: usize) -> Option<(f64, String)> {
        let opts = &self.options.candlestick;
        if !opts.price_line_visible || self.price_scale.is_empty() {
            return None;
        }
        let last = self.bars.last()?;
        let color = if !opts.price_line_color.is_empty() {
            opts.price_line_color.clone()
        } else {
            self.bar_color(last).to_string()
        };
        Some((
            self.price_scale
                .price_to_coordinate(last.close, self.bars[first].close),
            color,
        ))
    }

    fn render_pane(&mut self) -> Vec<Prim> {
        self.recalculate_price_scale();
        let scope = self.scope();
        let mut ctx = Canvas::default();

        ctx.save();
        ctx.set_fill_style(&self.options.background);
        ctx.fill_rect(0.0, 0.0, scope.bitmap_width, scope.bitmap_height);
        ctx.restore();

        let time_marks: Vec<f64> = self.time_scale.marks().iter().map(|m| m.coord).collect();
        let price_marks: Vec<f64> = self.price_scale.marks().iter().map(|m| m.coord).collect();
        ctx.save();
        grid::draw(
            &mut ctx,
            &scope,
            &GridData {
                vert_lines_visible: self.options.grid_vert.visible,
                vert_lines_color: &self.options.grid_vert.color,
                vert_line_style: self.options.grid_vert.style,
                time_marks: &time_marks,
                horz_lines_visible: self.options.grid_horz.visible,
                horz_lines_color: &self.options.grid_horz.color,
                horz_line_style: self.options.grid_horz.style,
                price_marks: &price_marks,
            },
        );
        ctx.restore();

        let Some(first) = self.first_bar() else {
            return ctx.prims;
        };
        if self.options.volume.is_some() && self.has_candles() {
            self.recalculate_volume_scale();
        }
        if !self.watermark.0.is_empty() {
            // 字高取圖區高的四成，但整串不超過圖區寬的八成；最大 120
            let n = self.watermark.0.chars().count() as f64;
            let size = ((self.pane_height * 0.4)
                .min(self.pane_width * 0.8 / n)
                .min(120.0)
                * self.watermark_scale)
                .floor();
            ctx.save();
            ctx.scale(scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
            ctx.set_font(&make_font(size, &self.options.font_family, Some("700")));
            ctx.set_fill_style(&self.watermark.1);
            ctx.set_text_align(TextAlign::Center);
            ctx.set_text_baseline(TextBaseline::Middle);
            ctx.fill_text(
                &self.watermark.0,
                self.pane_width / 2.0,
                self.pane_height / 2.0,
            );
            ctx.restore();
        }
        let mut written: Vec<(f64, f64)> = Vec::new();
        for (k, b) in self.time_bands.iter().enumerate() {
            let x = |t: HorzTime| {
                let i = self.time_scale.time_to_index(t, true)?;
                Some(self.time_scale.index_to_coordinate(i))
            };
            if let (Some(a), Some(z)) = (x(b.from), x(b.to)) {
                let (left, w) = (a.min(z), (a - z).abs().max(2.0));
                ctx.save();
                ctx.scale(scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
                ctx.set_fill_style(&b.color);
                ctx.fill_rect(left, 0.0, w, self.pane_height);
                let label = self.time_band_labels.get(k).map_or("", String::as_str);
                let font = make_font(
                    self.options.font_size - 1.0,
                    &self.options.font_family,
                    None,
                );
                let tw = measure_text(self.measurer.as_ref(), label, &font);
                // 放得下寫在帶子正中；太窄（整天看的收盤集合只有幾 px）寫在帶子左邊，右邊對齊帶子；
                // 跟已經寫的字疊到、或超出左緣就不寫
                let span = if tw + 6.0 <= w {
                    (left + (w - tw) / 2.0, left + (w + tw) / 2.0)
                } else {
                    (left - 3.0 - tw, left - 3.0)
                };
                let clear = (written.iter()).all(|&(a, z)| span.1 + 4.0 <= a || span.0 >= z + 4.0);
                if !label.is_empty() && span.0 >= 0.0 && clear {
                    written.push(span);
                    ctx.set_font(&font);
                    ctx.set_fill_style(&self.options.text_color);
                    ctx.set_text_align(TextAlign::Left);
                    ctx.set_text_baseline(TextBaseline::Middle);
                    // 上緣留給資訊列的（set_min_top_px）從那下面寫，不跟左上角那行疊（手機策略圖 12/18）
                    let y = self.price_scale.min_top_px() + 4.0 + self.options.font_size / 2.0;
                    ctx.fill_text(label, span.0, y);
                }
                ctx.restore();
            }
        }
        for b in &self.bands {
            self.draw_band(&mut ctx, &scope, b);
        }
        // 游標停在面積圖上（hoveredSeriesOnTop）：其他數列不換順序，它的填色照原位置畫，
        // 線和價格線最後畫（PaneWidget._drawSources 的 hoveredSplitSource）
        let split = self.hovered_source.filter(|s| {
            self.options.hovered_series_on_top
                && matches!(s, Source::Line(i) if self.lines.get(*i).is_some_and(|l| l.options.area.is_some() || l.options.baseline.is_some()))
        });
        let order = if split.is_some() {
            self.sources()
        } else {
            self.rendering_order()
        };
        for src in order {
            match src {
                Source::Candles => {
                    let (items, _) = self.candle_items(first);
                    let opts = &self.options.candlestick;
                    ctx.save();
                    if self.closes_only() {
                        // 只有收盤價（港股指數正式只給 {t,c}）：畫收盤線，不畫一排橫線 K 棒（#143）
                        let pts: Vec<LinePoint> = (items.iter())
                            .map(|it| LinePoint {
                                x: it.x,
                                y: it.close_y,
                            })
                            .collect();
                        line_render::draw(
                            &mut ctx,
                            &scope,
                            &LineData {
                                items: &pts,
                                colors: Vec::new(),
                                steps: false,
                                color: &self.options.text_color,
                                line_width: 2.0,
                                line_style: LineStyle::Solid,
                                bar_width: self.time_scale.bar_spacing(),
                                point_markers_radius: None,
                                baseline: None,
                            },
                        );
                    } else {
                        candlesticks::draw(
                            &mut ctx,
                            &scope,
                            &CandlesticksData {
                                bars: &items,
                                bar_spacing: self.time_scale.bar_spacing(),
                                wick_visible: opts.wick_visible,
                                border_visible: opts.border_visible,
                            },
                        );
                    }
                    ctx.restore();
                    if let Some((y, color)) = self.price_line(first) {
                        horizontal_line::draw(
                            &mut ctx,
                            &scope,
                            &HorizontalLineData {
                                y,
                                color: &color,
                                line_width: opts.price_line_width,
                                line_style: opts.price_line_style,
                            },
                        );
                    }
                    self.draw_price_lines(&mut ctx, &scope, src);
                    if self.options.marker_text_background.is_none() {
                        self.draw_markers(&mut ctx, &scope);
                    }
                    let fv = self.bars[first].close;
                    for d in &self.drawings {
                        drawings::draw(
                            &mut ctx,
                            &scope,
                            self.measurer.as_ref(),
                            d,
                            &|t| self.drawing_x(t),
                            &|p| Some(self.price_scale.price_to_coordinate(p, fv)),
                            (
                                &self.options.candlestick.up_color,
                                &self.options.candlestick.down_color,
                            ),
                        );
                    }
                }
                Source::Volume => {
                    let items = self.volume_items(first);
                    ctx.save();
                    histogram::draw(
                        &mut ctx,
                        &scope,
                        &HistogramData {
                            items: &items,
                            bar_spacing: self.time_scale.bar_spacing(),
                            histogram_base: self
                                .volume_scale
                                .price_to_coordinate(0.0, self.bars[first].volume),
                        },
                    );
                    ctx.restore();
                }
                Source::Histogram(hi) => {
                    self.draw_base_line(&mut ctx, &scope, src);
                    let (items, base) = self.histogram_items(hi);
                    if self.spike_caps() != (None, None) {
                        self.draw_spikes(&mut ctx, &scope, hi, &items);
                    } else {
                        ctx.save();
                        histogram::draw(
                            &mut ctx,
                            &scope,
                            &HistogramData {
                                items: &items,
                                bar_spacing: self.time_scale.bar_spacing(),
                                histogram_base: base,
                            },
                        );
                        ctx.restore();
                    }
                    self.draw_series_price_line(&mut ctx, &scope, src);
                    self.draw_price_lines(&mut ctx, &scope, src);
                }
                Source::Line(li) => {
                    self.draw_base_line(&mut ctx, &scope, src);
                    let o = &self.lines[li].options;
                    if let Some(b) = self.baseline_of(li) {
                        let pts = self.line_points(li);
                        let d = self.line_data(li, &pts, Some(&b));
                        line_render::draw_baseline_area(&mut ctx, &scope, &d, &b);
                    } else if let Some(a) = &o.area {
                        let pts = self.line_points(li);
                        line_render::draw_area(
                            &mut ctx,
                            &scope,
                            &self.line_data(li, &pts, None),
                            if a.invert { 0.0 } else { self.pane_height },
                            &a.top_color,
                            &a.bottom_color,
                        );
                    }
                    if split != Some(src) {
                        self.draw_line_series(&mut ctx, &scope, li);
                    }
                }
            }
        }
        if let Some(Source::Line(li)) = split {
            self.draw_line_series(&mut ctx, &scope, li);
        }
        if !self.has_candles() || self.options.marker_text_background.is_some() {
            self.draw_markers(&mut ctx, &scope);
        }
        self.draw_spike_labels(&mut ctx, &scope);
        self.draw_pane_labels(&mut ctx, &scope);
        ctx.prims
    }

    fn line_data<'a>(
        &'a self,
        li: usize,
        pts: &'a [LinePoint],
        baseline: Option<&'a line_render::Baseline<'a>>,
    ) -> LineData<'a> {
        let o = &self.lines[li].options;
        // 可見點的顏色（line_points 同一批點）
        let colors = if o.point_colors.is_empty() {
            Vec::new()
        } else {
            self.visible_values(Source::Line(li))
                .iter()
                .map(|&(i, _)| {
                    o.point_colors
                        .get(i as usize)
                        .and_then(Option::as_deref)
                        .unwrap_or(&o.color)
                })
                .collect()
        };
        LineData {
            baseline,
            items: pts,
            colors,
            steps: o.steps,
            color: &o.color,
            line_width: o.width,
            line_style: o.style,
            bar_width: self.time_scale.bar_spacing(),
            point_markers_radius: o.points_radius(),
        }
    }

    /// 基線圖的基線 y（基準值用這條線的價格軸和第一個值換）和顏色；不是基線圖或沒有值是 None
    fn baseline_of(&self, li: usize) -> Option<line_render::Baseline<'_>> {
        let b = self.lines[li].options.baseline.as_ref()?;
        let (fv, _) = self.line_first_value(li)?;
        Some(line_render::Baseline {
            y: self
                .scale_of(Source::Line(li))?
                .price_to_coordinate(b.base_value, fv),
            top_line_color: &b.top_line_color,
            bottom_line_color: &b.bottom_line_color,
            top_fill_color1: &b.top_fill_color1,
            top_fill_color2: &b.top_fill_color2,
            bottom_fill_color1: &b.bottom_fill_color1,
            bottom_fill_color2: &b.bottom_fill_color2,
        })
    }

    /// 線（面積圖、基線圖的線）、它的最新值虛線、掛在它上面的價格線
    /// SeriesHorizontalBaseLinePaneView：百分比軸上每個數列在自己起算值（0%）畫一條線（baseLineVisible 預設開、
    /// #B2B5BE、寬 1、實線）；疊加軸上的不畫
    fn draw_base_line(&self, ctx: &mut Canvas, scope: &Scope, s: Source) {
        let (false, Some(scale), Some((fv, _))) =
            (self.on_overlay(s), self.scale_of(s), self.first_value_of(s))
        else {
            return;
        };
        if !scale.is_percentage() {
            return;
        }
        horizontal_line::draw(
            ctx,
            scope,
            &HorizontalLineData {
                y: scale.price_to_coordinate(fv, fv),
                color: "#B2B5BE",
                line_width: 1.0,
                line_style: LineStyle::Solid,
            },
        );
    }

    /// 框 r 碰到幾根 K 棒（高到低）、幾段線
    fn series_hits(&self, r: [f64; 4]) -> usize {
        let half_bar = self.time_scale.bar_spacing() * 0.4;
        let (i0, i1) = (
            self.time_scale.coordinate_to_index(r[0] - half_bar) - 1,
            self.time_scale.coordinate_to_index(r[2] + half_bar) + 1,
        );
        let mut n = 0;
        if let (true, Some(fv)) = (self.has_candles(), self.price_scale.first_value()) {
            for i in i0.max(0)..=i1 {
                let Some(b) = self.bars.get(i as usize) else {
                    continue;
                };
                let x = self.time_scale.index_to_coordinate(i);
                let y = |v| self.price_scale.price_to_coordinate(v, fv);
                n += overlaps(r, [x - half_bar, y(b.high), x + half_bar, y(b.low)]) as usize;
            }
        }
        for li in 0..self.lines.len() {
            let (Some((fv, _)), Some(scale)) =
                (self.line_first_value(li), self.scale_of(Source::Line(li)))
            else {
                continue;
            };
            let pt = |i: i64| {
                self.line_value(li, i).map(|v| {
                    (
                        self.time_scale.index_to_coordinate(i),
                        scale.price_to_coordinate_fast(v, fv),
                    )
                })
            };
            for i in i0..i1 {
                let (Some((xa, ya)), Some((xb, yb))) = (pt(i), pt(i + 1)) else {
                    continue;
                };
                // 線段夾在框左右之間那段的上下範圍
                let (x0, x1) = (xa.max(r[0]), xb.min(r[2]));
                if x0 > x1 {
                    continue;
                }
                let y = |x: f64| ya + (yb - ya) * (x - xa) / (xb - xa).max(1e-9);
                let (y0, y1) = (y(x0), y(x1));
                n += (y0.min(y1) - 1.0 < r[3] && r[1] < y0.max(y1) + 1.0) as usize;
            }
        }
        n
    }

    /// 框 r 碰到幾根成交量柱
    fn volume_hits(&self, r: [f64; 4]) -> usize {
        let (Some(scale), Some(fv)) = (
            self.scale_of(Source::Volume),
            self.volume_scale.first_value(),
        ) else {
            return 0;
        };
        let half_bar = self.time_scale.bar_spacing() * 0.4;
        let i0 = self.time_scale.coordinate_to_index(r[0] - half_bar) - 1;
        let i1 = self.time_scale.coordinate_to_index(r[2] + half_bar) + 1;
        (i0.max(0)..=i1)
            .filter(|&i| {
                self.bars.get(i as usize).is_some_and(|b| {
                    let x = self.time_scale.index_to_coordinate(i);
                    let top = scale.price_to_coordinate(b.volume, fv);
                    overlaps(r, [x - half_bar, top, x + half_bar, self.pane_height])
                })
            })
            .count()
    }

    /// 移進圖區的膠囊右緣放哪：從貼著價格軸往左找第一個不蓋到 K 棒、線、量柱、標記的位置，
    /// 整排都會蓋到就放蓋到最少的，離價格軸每遠 12px 多算一根：圖中間只少蓋幾根不值得滑過去
    /// （一樣取靠右的；蓋到一個標記或型態字算蓋到 100 根 K 棒，寧可蓋 K 棒）。最遠滑到圖寬一半，再遠就看不出跟價格軸的關係；
    /// 上次的位置沒有比較差就留著（拖動時不跳）；
    /// App 給的保留區（`set_pill_keepout`）寧可蓋到 K 棒也不進去。
    /// shortcut: 不避開副圖的直方圖，被擋到時再加
    fn in_pane_pill_right(&self, p: &Pill, marks: &[[f64; 4]]) -> f64 {
        const STEP: f64 = 12.0;
        let w = axis_pills::pill_width_sized(
            &p.label,
            &p.text,
            p.emphasis,
            self.options.pill_font_size,
            self.measurer.as_ref(),
        );
        let half = axis_pills::PILL_H / 2.0;
        // K 棒讓位給量價分布時，膠囊也靠到長條區左邊，不蓋住長條
        let start = self.pane_width - self.vp_reserve_width() - axis_pills::RIGHT_INSET;
        let farthest = start.min(self.pane_width / 2.0 + w);
        let cost = |right: f64| {
            let r = [right - w, p.y - half, right, p.y + half];
            let n = self.series_hits(r)
                + self.volume_hits(r)
                // 標記和型態字：蓋到就看不到是什麼，比蓋到一整顆膠囊寬的 K 棒還糟（一根算一個）
                + 100 * marks.iter().filter(|&&m| overlaps(r, m)).count()
                + 1000
                    * self
                        .pill_keepout
                        .iter()
                        .filter(|&&k| overlaps(r, k))
                        .count();
            // 什麼都沒蓋到的位置多遠都好
            if n == 0 {
                0
            } else {
                n + ((start - right) / STEP).round() as usize
            }
        };
        let mut spots = self.pill_spots.borrow_mut();
        let last = spots
            .get(&p.label)
            .copied()
            .filter(|x| (farthest..=start).contains(x))
            .map(|x| (cost(x), x));
        let mut best = last.unwrap_or((usize::MAX, start));
        let mut right = start;
        // 右半邊都蓋到標記或交易線的框（委託一多排滿右半邊）才再往左找到左緣
        while (best.0 > 0 && right >= farthest) || (best.0 >= 100 && right >= w) {
            let n = cost(right);
            if n < best.0 {
                best = (n, right);
            }
            right -= STEP;
        }
        spots.insert(p.label.clone(), best.1);
        best.1
    }

    /// 標記的形狀和字佔的框
    fn marker_boxes(&self) -> Vec<[f64; 4]> {
        let fs = self.options.font_size;
        let font = make_font(fs, &self.options.font_family, None);
        let mut v = Vec::new();
        for it in self.marker_items() {
            let h = it.size / 2.0;
            v.push([it.x - h, it.y - h, it.x + h, it.y + h]);
            if let Some((t, y)) = &it.text {
                let hw = measure_text(self.measurer.as_ref(), t, &font) / 2.0;
                let cx = it.x + it.text_dx;
                v.push([cx - hw, y - fs * 0.6, cx + hw, y + fs * 0.6]);
            }
        }
        v
    }

    /// 兩條線之間的多邊形：照可見的連續點走，交叉處切開換色
    /// App 的 marker_text_spread：字框跟別的字、標記的形狀疊到，或（K 棒上下的標記）碰到 K 棒高低、線，
    /// 就往外移一行（上方的往上、其他往下），移 3 行還碰到、出了圖區上下或進了保留區，試標記的右邊、左邊，都不行就不畫字；左右超出圖區的往內推
    fn spread_marker_texts(&self, out: &mut [markers::Item], ups: &[(bool, bool)]) {
        let fs = self.options.font_size;
        let font = make_font(fs, &self.options.font_family, None);
        let (pw, ph) = (self.pane_width, self.pane_height);
        let mut placed: Vec<[f64; 4]> = out
            .iter()
            .filter(|it| it.size > 0.0)
            .map(|it| {
                let h = it.size / 2.0;
                [it.x - h, it.y - h, it.x + h, it.y + h]
            })
            .collect();
        for (it, &(up, avoid_series)) in out.iter_mut().zip(ups) {
            let Some((text, ty)) = &mut it.text else {
                continue;
            };
            let hw = measure_text(self.measurer.as_ref(), text, &font) / 2.0;
            let cx = if pw > 2.0 * hw + 4.0 {
                it.x.clamp(hw + 2.0, pw - hw - 2.0)
            } else {
                it.x
            };
            let rect = |x: f64, y: f64| [x - hw, y - fs * 0.6, x + hw, y + fs * 0.6];
            let free = |r: [f64; 4]| {
                r[1] >= 0.0
                    && r[3] <= ph
                    && !self.pill_keepout.iter().any(|&q| overlaps(r, q))
                    && !placed.iter().any(|&q| overlaps(r, q))
                    && !(avoid_series && self.series_hits(r) > 0)
            };
            let step = if up { -fs * 1.2 } else { fs * 1.2 };
            // 往外都放不下時（圖頂、App 的圖例），試標記的右邊、左邊
            let beside = it.size / 2.0 + 3.0 + hw;
            let spot = (0..4)
                .map(|k| (cx, *ty + k as f64 * step))
                .chain(
                    [it.x + beside, it.x - beside]
                        .into_iter()
                        .filter(|x| x - hw >= 0.0 && x + hw <= pw)
                        .map(|x| (x, it.y)),
                )
                .find(|&(x, y)| free(rect(x, y)));
            match spot {
                Some((x, y)) => {
                    *ty = y;
                    it.text_dx = x - it.x;
                    placed.push(rect(x, y));
                }
                None => it.text = None,
            }
        }
    }

    fn draw_markers(&self, ctx: &mut Canvas, scope: &Scope) {
        let items = self.marker_items();
        if items.is_empty() {
            return;
        }
        let font = make_font(self.options.font_size, &self.options.font_family, None);
        let bg =
            (self.options.marker_text_background.as_deref()).map(|c| (c, self.options.font_size));
        ctx.save();
        markers::draw(ctx, scope, &font, self.measurer.as_ref(), &items, bg);
        ctx.restore();
    }

    fn draw_band(&self, ctx: &mut Canvas, scope: &Scope, b: &Band) {
        let ys = |li: usize| -> Option<Vec<Option<f64>>> {
            let (fv, _) = self.line_first_value(li)?;
            let scale = self.scale_of(Source::Line(li))?;
            Some(
                (0..self.n_points() as i64)
                    .map(|i| {
                        self.line_value(li, i)
                            .map(|v| scale.price_to_coordinate_fast(v, fv))
                    })
                    .collect(),
            )
        };
        let (Some(up), Some(lo), Some((l, r))) = (
            ys(b.upper),
            ys(b.lower),
            self.time_scale.visible_strict_range(),
        ) else {
            return;
        };
        let (hpr, vpr) = (scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
        let mut fill = |top: &[(f64, f64)], bot: &[(f64, f64)], above: bool| {
            if top.len() < 2 {
                return;
            }
            ctx.begin_path();
            for (k, &(x, y)) in top.iter().chain(bot.iter().rev()).enumerate() {
                if k == 0 {
                    ctx.move_to(x * hpr, y * vpr);
                } else {
                    ctx.line_to(x * hpr, y * vpr);
                }
            }
            ctx.close_path();
            ctx.set_fill_style(if above {
                &b.color
            } else {
                b.color_below.as_ref().unwrap_or(&b.color)
            });
            ctx.fill();
        };
        let (mut top, mut bot) = (Vec::<(f64, f64)>::new(), Vec::<(f64, f64)>::new());
        let mut prev: Option<(f64, f64, f64)> = None;
        let from = (l - 1).max(0) as usize;
        let to = ((r + 2).max(0) as usize).min(up.len()).min(lo.len());
        for i in from..to {
            if !self.left_of_column(i as i64) {
                break;
            }
            let (Some(yu), Some(yl)) = (up[i], lo[i]) else {
                fill(&top, &bot, prev.is_some_and(|p| p.1 <= p.2));
                (top, bot, prev) = (Vec::new(), Vec::new(), None);
                continue;
            };
            let x = self.time_scale.index_to_coordinate_f(i as f64);
            if let Some((px, pu, pl)) = prev {
                let (d0, d1) = (pl - pu, yl - yu);
                if d0 * d1 < 0.0 {
                    // 交叉點：兩條線的 y 差變號的地方
                    let t = d0 / (d0 - d1);
                    let c = (px + (x - px) * t, pu + (yu - pu) * t);
                    top.push(c);
                    bot.push(c);
                    fill(&top, &bot, d0 > 0.0);
                    (top, bot) = (vec![c], vec![c]);
                }
            }
            top.push((x, yu));
            bot.push((x, yl));
            prev = Some((x, yu, yl));
        }
        fill(&top, &bot, prev.is_some_and(|p| p.1 <= p.2));
    }

    fn draw_line_series(&self, ctx: &mut Canvas, scope: &Scope, li: usize) {
        let pts = self.line_points(li);
        let b = self.baseline_of(li);
        let data = self.line_data(li, &pts, b.as_ref());
        let idx: Vec<i64> = if self.lines[li].options.break_on_gap {
            (self.visible_values(Source::Line(li)).iter())
                .map(|v| v.0)
                .collect()
        } else {
            Vec::new()
        };
        let start = ctx.prims.len();
        if idx.len() != pts.len() {
            line_render::draw(ctx, scope, &data);
        } else {
            // 索引連續的點是一段，各畫各的
            let mut from = 0;
            for to in 1..=idx.len() {
                if to < idx.len() && idx[to] == idx[to - 1] + 1 {
                    continue;
                }
                let colors = data.colors.get(from..to).map_or(Vec::new(), <[_]>::to_vec);
                let run = LineData {
                    items: &pts[from..to],
                    colors,
                    steps: data.steps,
                    color: data.color,
                    line_width: data.line_width,
                    line_style: data.line_style,
                    bar_width: data.bar_width,
                    point_markers_radius: data.point_markers_radius,
                    baseline: data.baseline,
                };
                line_render::draw(ctx, scope, &run);
                from = to;
            }
        }
        self.draw_series_price_line(ctx, scope, Source::Line(li));
        self.draw_price_lines(ctx, scope, Source::Line(li));
        if self.line_paint.is_some() {
            for p in &mut ctx.prims[start..] {
                if let Prim::Stroke { color, .. } | Prim::Fill { color, .. } = p {
                    *color = self.paint(color);
                }
            }
        }
    }
}

/// 折線裁到 y 在 top～bottom：出界的點貼到緣上、跨過緣的地方補交點（圖內那段斜率不變）
fn clip_points(pts: &[LinePoint], top: f64, bottom: f64) -> Vec<LinePoint> {
    let mut out: Vec<LinePoint> = Vec::with_capacity(pts.len());
    for (i, p) in pts.iter().enumerate() {
        if let Some(a) = i.checked_sub(1).map(|j| &pts[j]) {
            let mut cross: Vec<f64> = [top, bottom]
                .into_iter()
                .filter(|e| (a.y < *e) != (p.y < *e))
                .map(|e| (e - a.y) / (p.y - a.y))
                .collect();
            cross.sort_by(f64::total_cmp);
            out.extend(cross.into_iter().map(|t| LinePoint {
                x: a.x + t * (p.x - a.x),
                y: (a.y + t * (p.y - a.y)).clamp(top, bottom),
            }));
        }
        out.push(LinePoint {
            x: p.x,
            y: p.y.max(top).min(bottom),
        });
    }
    out
}

/// price-axis-widget.ts recalculateOverlapping
fn recalculate_overlapping(
    labels: &mut [LabelData],
    order: &[usize],
    direction: f64,
    scale_height: f64,
    o: &RendererOptions,
) {
    if order.is_empty() {
        return;
    }
    let mut group_start = 0;
    let init_h = labels[order[0]].height(o);
    let mut space = if direction == 1.0 {
        scale_height / 2.0 - (labels[order[0]].render_coord() - init_h / 2.0)
    } else {
        labels[order[0]].render_coord() - init_h / 2.0 - scale_height / 2.0
    };
    space = space.max(0.0);
    for i in 1..order.len() {
        let height = labels[order[i - 1]].height(o);
        let coord = labels[order[i]].render_coord();
        let prev = labels[order[i - 1]].render_coord();
        let overlap = if direction == 1.0 {
            coord > prev - height
        } else {
            coord < prev + height
        };
        if overlap {
            let rc = prev - height * direction;
            labels[order[i]].render_coordinate = Some(rc);
            let edge = rc - direction * height / 2.0;
            let out = if direction == 1.0 {
                edge < 0.0
            } else {
                edge > scale_height
            };
            if out && space > 0.0 {
                let desired = if direction == 1.0 {
                    -1.0 - edge
                } else {
                    edge - scale_height
                };
                let shift = desired.min(space);
                for &k in &order[group_start..] {
                    let c = labels[k].render_coord();
                    labels[k].render_coordinate = Some(c + direction * shift);
                }
                space -= shift;
            }
        } else {
            group_start = i;
            space = if direction == 1.0 {
                prev - height - coord
            } else {
                coord - (prev + height)
            };
        }
    }
}

/// visibleTimedValues(extendedRange)：照索引排好的點裡，落在 [l, r] 的範圍再左右各多一個
fn extended_range(idx: &[i64], l: i64, r: i64) -> (usize, usize) {
    let len = idx.len();
    let mut from = idx.partition_point(|&i| i < l);
    let mut to = idx.partition_point(|&i| i <= r);
    if from > 0 && from < len && idx[from] >= l {
        from -= 1;
    }
    if to > 0 && to < len && idx[to - 1] <= r {
        to += 1;
    }
    (from, to.max(from))
}

/// 價格軸上的字和標籤：右軸靠左（貼圖區那邊），左軸靠右
fn axis_label_align(left: bool) -> TextAlign {
    if left {
        TextAlign::Right
    } else {
        TextAlign::Left
    }
}

/// suggestChartSize：整張圖的寬高往下取整數再取偶數
pub(crate) fn suggest_chart_size(v: f64) -> f64 {
    let v = v.floor();
    v - v % 2.0
}

/// 截頂的柱子：緣上小段和主體之間，主體從離緣這麼遠開始
const SPIKE_GAP: f64 = 5.0;

/// 兩個框 [左, 上, 右, 下] 有沒有疊到
fn overlaps(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

#[cfg(test)]
mod tests {
    use super::value_area_rows;

    #[test]
    fn value_area_rows_clip_and_min_height() {
        assert_eq!(value_area_rows(40.0, 10.0, 100.0), Some((10.0, 40.0)));
        assert_eq!(value_area_rows(-20.0, 150.0, 100.0), Some((0.0, 100.0)));
        assert_eq!(value_area_rows(50.0, 50.0, 100.0), Some((50.0, 51.0)));
        // 上緣剛好在圖區下緣：不畫；差一點點：畫 1px
        assert_eq!(value_area_rows(100.0, 130.0, 100.0), None);
        assert_eq!(value_area_rows(99.5, 130.0, 100.0), Some((99.5, 100.5)));
    }
}
