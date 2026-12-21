//! src/model/price-scale.ts（算圖用到的部分：價格範圍、座標換算、刻度、文字）。
//! 不搬：事件（Delegate）、拖曳縮放的狀態以外的 UI 互動。快取改成每次重算，結果一樣。

use super::price_range::PriceRange;
use super::price_scale_conversions::*;
use super::price_tick_mark_builder;
use crate::formatters::{Formatter, IPriceFormatter, PercentageFormatter, PriceFormatter};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PriceScaleMode {
    #[default]
    Normal,
    Logarithmic,
    Percentage,
    IndexedTo100,
}

/// PriceScaleOptions 裡影響算圖的欄位；預設值同 price-scale-options-defaults.ts。
#[derive(Clone, Debug)]
pub struct PriceScaleOptions {
    pub auto_scale: bool,
    pub mode: PriceScaleMode,
    pub invert_scale: bool,
    pub align_labels: bool,
    pub scale_margins_top: f64,
    pub scale_margins_bottom: f64,
    pub border_visible: bool,
    pub border_color: String,
    /// None＝用 layout.textColor
    pub text_color: Option<String>,
    pub entire_text_only: bool,
    pub visible: bool,
    pub ticks_visible: bool,
    pub minimum_width: f64,
    pub ensure_edge_tick_marks_visible: bool,
    pub tick_mark_density: f64,
    /// 不標負的刻度（K 線主圖：價格不會是負的，但下緣留給成交量那段在價格範圍很寬時會算到負的）；
    /// lightweight-charts 沒有這個選項，預設 false；只管 Normal 模式
    pub no_negative_marks: bool,
    /// 不標進下緣留白（scale_margins_bottom）那段的刻度（K 線主圖：那段畫成交量）；lightweight-charts 沒有，預設 false
    pub no_bottom_margin_marks: bool,
    /// 刻度少於這個數時，把刻度間距縮小（最小到 1.2 個字高）再排一次（App 矮的副圖：圖區 72px 時間距撐到只剩 0）；
    /// lightweight-charts 沒有，預設 0＝照原本
    pub min_tick_marks: usize,
    /// 軸最上面一行單位（「%」「張」「億」）；lightweight-charts 沒有，預設空字串＝不畫。跟它上下疊到的刻度字不畫
    pub unit: String,
}

impl Default for PriceScaleOptions {
    fn default() -> Self {
        Self {
            auto_scale: true,
            mode: PriceScaleMode::Normal,
            invert_scale: false,
            align_labels: true,
            scale_margins_top: 0.2,
            scale_margins_bottom: 0.1,
            border_visible: true,
            border_color: "#2B2B43".into(),
            text_color: None,
            entire_text_only: false,
            visible: false,
            ticks_visible: false,
            minimum_width: 0.0,
            ensure_edge_tick_marks_visible: false,
            tick_mark_density: 2.5,
            no_negative_marks: false,
            no_bottom_margin_marks: false,
            min_tick_marks: 0,
            unit: String::new(),
        }
    }
}

/// 掛在價格軸上的資料來源（lightweight-charts 的 IPriceDataSource，只取算圖要的值）。
/// `range`、`margins` 是呼叫端依可見的 K 棒範圍算好的 autoscaleInfo。
#[derive(Clone, Debug)]
pub struct PriceSource {
    /// (值, 時間點)；沒有資料時是 None。
    pub first_value: Option<(f64, i64)>,
    pub range: Option<PriceRange>,
    /// (above, below) px
    pub margins: Option<(f64, f64)>,
    pub base: f64,
    pub zorder: i32,
    pub formatter: Formatter,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PriceMark {
    pub coord: f64,
    pub label: String,
    pub logical: f64,
}

#[derive(Clone, Debug)]
pub struct PriceScale {
    options: PriceScaleOptions,
    font_size: f64,
    height: f64,
    price_range: Option<PriceRange>,
    is_custom_price_range: bool,
    /// 拖曳縮放／捲動開始時的價格範圍（_priceRangeSnapshot）
    price_range_snapshot: Option<PriceRange>,
    scale_start_point: Option<f64>,
    scroll_start_point: Option<f64>,
    /// 上緣至少留幾 px（`set_min_top_px`；lightweight-charts 沒有，預設 0）
    min_top_px: f64,
    margin_above: f64,
    margin_below: f64,
    sources: Vec<PriceSource>,
    formatter_source: Option<usize>,
    formatter: Formatter,
    mark_base: f64,
    log_formula: LogFormula,
}

impl PriceScale {
    pub fn new(options: PriceScaleOptions, font_size: f64) -> Self {
        let mut s = Self {
            options,
            font_size,
            height: 0.0,
            price_range: None,
            is_custom_price_range: false,
            price_range_snapshot: None,
            scale_start_point: None,
            scroll_start_point: None,
            min_top_px: 0.0,
            margin_above: 0.0,
            margin_below: 0.0,
            sources: Vec::new(),
            formatter_source: None,
            formatter: Formatter::Price(PriceFormatter::new(100, 1.0)),
            mark_base: 100.0,
            log_formula: log_formula_for_price_range(None),
        };
        s.update_formatter();
        s
    }

    pub fn options(&self) -> &PriceScaleOptions {
        &self.options
    }
    pub(crate) fn set_border_color(&mut self, color: &str) {
        self.options.border_color = color.into();
    }
    pub fn font_size(&self) -> f64 {
        self.font_size
    }
    pub fn height(&self) -> f64 {
        self.height
    }
    pub fn set_height(&mut self, h: f64) {
        self.height = h;
    }
    pub fn set_scale_margins_bottom(&mut self, m: f64) {
        self.options.scale_margins_bottom = m;
    }
    pub fn is_log(&self) -> bool {
        self.options.mode == PriceScaleMode::Logarithmic
    }
    pub fn is_percentage(&self) -> bool {
        self.options.mode == PriceScaleMode::Percentage
    }
    pub fn is_indexed_to_100(&self) -> bool {
        self.options.mode == PriceScaleMode::IndexedTo100
    }
    pub fn is_inverted(&self) -> bool {
        self.options.invert_scale
    }
    pub fn is_auto_scale(&self) -> bool {
        self.options.auto_scale
    }
    pub fn log_formula(&self) -> LogFormula {
        self.log_formula
    }
    pub fn price_range(&self) -> Option<PriceRange> {
        self.price_range
    }
    pub fn formatter(&self) -> &Formatter {
        &self.formatter
    }

    /// 換資料來源（addDataSource／removeDataSource 的整批版本）。
    pub fn set_sources(&mut self, sources: Vec<PriceSource>) {
        let was_empty = self.sources.is_empty();
        self.sources = sources;
        if self.sources.is_empty() && !was_empty {
            self.options.auto_scale = true;
            self.price_range = None;
        }
        self.update_formatter();
    }

    /// minimumWidth：多張圖上下排時設成大家最寬的那個，價格軸就等寬
    pub fn set_minimum_width(&mut self, w: f64) {
        self.options.minimum_width = w;
    }

    /// setMode({ autoScale })
    pub fn set_auto_scale(&mut self, v: bool) {
        self.options.auto_scale = v;
    }

    /// 拖曳價格軸縮放（startScale／scaleTo／endScale）。x 是價格軸裡的 y 座標。
    pub fn start_scale(&mut self, x: f64) {
        if self.is_percentage() || self.is_indexed_to_100() {
            return;
        }
        if self.scale_start_point.is_some()
            || self.price_range_snapshot.is_some()
            || self.is_empty()
        {
            return;
        }
        self.scale_start_point = Some(self.height - x);
        self.price_range_snapshot = self.price_range;
    }

    pub fn scale_to(&mut self, x: f64) {
        if self.is_percentage() || self.is_indexed_to_100() {
            return;
        }
        let Some(start) = self.scale_start_point else {
            return;
        };
        self.set_auto_scale(false);
        let x = (self.height - x).max(0.0);
        let coeff = (start + (self.height - 1.0) * 0.2) / (x + (self.height - 1.0) * 0.2);
        let mut r = self.price_range_snapshot.expect("snapshot");
        r.scale_around_center(coeff.max(0.1));
        self.price_range = Some(r);
    }

    pub fn end_scale(&mut self) {
        if self.is_percentage() || self.is_indexed_to_100() {
            return;
        }
        self.scale_start_point = None;
        self.price_range_snapshot = None;
    }

    /// 不是自動縮放時拖曳圖區，價格跟著上下捲（startScroll／scrollTo／endScroll）。
    pub fn start_scroll(&mut self, x: f64) {
        if self.is_auto_scale()
            || self.scroll_start_point.is_some()
            || self.price_range_snapshot.is_some()
            || self.is_empty()
        {
            return;
        }
        self.scroll_start_point = Some(x);
        self.price_range_snapshot = self.price_range;
    }

    pub fn scroll_to(&mut self, x: f64) {
        if self.is_auto_scale() {
            return;
        }
        let Some(start) = self.scroll_start_point else {
            return;
        };
        let per_pixel =
            self.price_range.expect("price range").length() / (self.internal_height() - 1.0);
        let mut delta = x - start;
        if self.is_inverted() {
            delta *= -1.0;
        }
        let mut r = self.price_range_snapshot.expect("snapshot");
        r.shift(delta * per_pixel);
        self.price_range = Some(r);
    }

    pub fn end_scroll(&mut self) {
        if self.is_auto_scale() || self.scroll_start_point.is_none() {
            return;
        }
        self.scroll_start_point = None;
        self.price_range_snapshot = None;
    }

    pub fn set_custom_price_range(&mut self, r: Option<PriceRange>) {
        self.price_range = r;
        self.is_custom_price_range = r.is_some();
    }

    pub fn internal_height(&self) -> f64 {
        self.height - self.top_margin_px() - self.bottom_margin_px()
    }

    pub fn is_empty(&self) -> bool {
        self.height == 0.0 || self.price_range.is_none_or(|r| r.is_empty())
    }

    pub fn inverted_coordinate(&self, c: f64) -> f64 {
        if self.is_inverted() {
            c
        } else {
            self.height - 1.0 - c
        }
    }

    pub fn first_value(&self) -> Option<f64> {
        let mut result: Option<(f64, i64)> = None;
        for s in &self.sources {
            let Some(fv) = s.first_value else { continue };
            if result.is_none_or(|r| fv.1 < r.1) {
                result = Some(fv);
            }
        }
        result.map(|r| r.0)
    }

    pub fn min_move(&self) -> f64 {
        match self.formatter_source {
            Some(i) if !self.is_percentage() && !self.is_indexed_to_100() => {
                1.0 / self.sources[i].base
            }
            _ => 1.0,
        }
    }

    pub fn has_visible_edge_marks(&self) -> bool {
        self.options.ensure_edge_tick_marks_visible && self.is_auto_scale()
    }

    pub fn edge_marks_padding(&self) -> f64 {
        self.font_size / 2.0
    }

    pub fn mark_base(&self) -> f64 {
        self.mark_base
    }

    fn update_formatter(&mut self) {
        let mut zorder = i32::MAX as i64 + 1; // Infinity
        self.formatter_source = None;
        for (i, s) in self.sources.iter().enumerate() {
            if (s.zorder as i64) < zorder {
                zorder = s.zorder as i64;
                self.formatter_source = Some(i);
            }
        }
        let mut base = match self.formatter_source {
            Some(i) => crate::helpers::js::round(self.sources[i].base),
            None => 100.0,
        };
        self.formatter = Formatter::Price(PriceFormatter::new(100, 1.0));
        if self.is_percentage() {
            self.formatter = Formatter::Percentage(PercentageFormatter::new(100));
            base = 100.0;
        } else if self.is_indexed_to_100() {
            base = 100.0;
        } else if let Some(i) = self.formatter_source {
            self.formatter = self.sources[i].formatter.clone();
        }
        self.mark_base = base;
    }

    fn top_margin_px(&self) -> f64 {
        let m = if self.is_inverted() {
            self.options.scale_margins_bottom * self.height + self.margin_below
        } else {
            self.options.scale_margins_top * self.height + self.margin_above
        };
        m.max(self.min_top_px)
    }

    pub fn min_top_px(&self) -> f64 {
        self.min_top_px
    }

    pub fn set_min_top_px(&mut self, px: f64) {
        self.min_top_px = px;
    }

    fn bottom_margin_px(&self) -> f64 {
        if self.is_inverted() {
            self.options.scale_margins_top * self.height + self.margin_above
        } else {
            self.options.scale_margins_bottom * self.height + self.margin_below
        }
    }

    pub fn price_to_coordinate(&self, mut price: f64, base: f64) -> f64 {
        if self.is_percentage() {
            price = to_percent(price, base);
        } else if self.is_indexed_to_100() {
            price = to_indexed_to_100(price, base);
        }
        self.logical_to_coordinate(price)
    }

    pub fn coordinate_to_price(&self, coord: f64, base: f64) -> f64 {
        self.logical_to_price(self.coordinate_to_logical(coord), base)
    }

    pub fn logical_to_price(&self, logical: f64, base: f64) -> f64 {
        if self.is_percentage() {
            from_percent(logical, base)
        } else if self.is_indexed_to_100() {
            from_indexed_to_100(logical, base)
        } else {
            logical
        }
    }

    /// 價格（已依模式轉好）→ 座標的轉換函式，給 barPricesToCoordinates／pointsArrayToCoordinates 用。
    pub fn price_transform(&self, price: f64, base: f64) -> f64 {
        match self.options.mode {
            PriceScaleMode::Percentage => to_percent(price, base),
            PriceScaleMode::IndexedTo100 => to_indexed_to_100(price, base),
            PriceScaleMode::Logarithmic => to_log(price, &self.log_formula),
            PriceScaleMode::Normal => price,
        }
    }

    /// pointsArrayToCoordinates／barPricesToCoordinates 的單一值版本（運算順序相同）。
    pub fn price_to_coordinate_fast(&self, price: f64, base: f64) -> f64 {
        let range = self.price_range.expect("price range");
        let min = range.min_value();
        let hmm = (self.internal_height() - 1.0) / (range.max_value() - min);
        let inv = self.bottom_margin_px() + hmm * (self.price_transform(price, base) - min);
        if self.is_inverted() {
            inv
        } else {
            self.height - 1.0 - inv
        }
    }

    pub fn logical_to_coordinate(&self, mut logical: f64) -> f64 {
        if self.is_empty() {
            return 0.0;
        }
        if self.is_log() && logical != 0.0 && !logical.is_nan() {
            logical = to_log(logical, &self.log_formula);
        }
        let range = self.price_range.unwrap();
        let inv = self.bottom_margin_px()
            + (self.internal_height() - 1.0) * (logical - range.min_value()) / range.length();
        self.inverted_coordinate(inv)
    }

    pub fn coordinate_to_logical(&self, coord: f64) -> f64 {
        if self.is_empty() {
            return 0.0;
        }
        let inv = self.inverted_coordinate(coord);
        let range = self.price_range.unwrap();
        let logical = range.min_value()
            + range.length() * ((inv - self.bottom_margin_px()) / (self.internal_height() - 1.0));
        if self.is_log() {
            from_log(logical, &self.log_formula)
        } else {
            logical
        }
    }

    pub fn marks(&self) -> Vec<PriceMark> {
        price_tick_mark_builder::build(self)
    }

    pub fn format_price(&self, price: f64, first_value: f64) -> String {
        match self.options.mode {
            PriceScaleMode::Percentage => self.formatter.format(to_percent(price, first_value)),
            PriceScaleMode::IndexedTo100 => {
                self.formatter.format(to_indexed_to_100(price, first_value))
            }
            _ => self.formatter.format(price),
        }
    }

    pub fn format_logical(&self, logical: f64) -> String {
        self.formatter.format(logical)
    }

    pub fn format_logical_tickmarks(&self, logicals: &[f64]) -> Vec<String> {
        self.formatter.format_tickmarks(logicals)
    }

    /// recalculatePriceRange＋_recalculatePriceRangeImpl：依資料來源重算價格範圍。
    pub fn recalculate_price_range(&mut self) {
        if self.is_custom_price_range && !self.is_auto_scale() {
            return;
        }
        let mut price_range: Option<PriceRange> = None;
        let mut margin_above: f64 = 0.0;
        let mut margin_below: f64 = 0.0;
        for s in &self.sources {
            let Some((first, _)) = s.first_value else {
                continue;
            };
            let Some(mut r) = s.range else { continue };
            r = match self.options.mode {
                PriceScaleMode::Logarithmic => convert_price_range_to_log(&r, &self.log_formula),
                PriceScaleMode::Percentage => to_percent_range(&r, first),
                PriceScaleMode::IndexedTo100 => to_indexed_to_100_range(&r, first),
                PriceScaleMode::Normal => r,
            };
            price_range = Some(match price_range {
                None => r,
                Some(p) => p.merge(&r),
            });
            if let Some((a, b)) = s.margins {
                margin_above = margin_above.max(a);
                margin_below = margin_below.max(b);
            }
        }
        if self.has_visible_edge_marks() {
            margin_above = margin_above.max(self.edge_marks_padding());
            margin_below = margin_below.max(self.edge_marks_padding());
        }
        self.margin_above = margin_above;
        self.margin_below = margin_below;

        match price_range {
            Some(mut r) => {
                if r.min_value() == r.max_value() {
                    if self.is_log() {
                        r = convert_price_range_from_log(&r, &self.log_formula);
                    }
                    let rel = if self.is_log() { 1e-8 } else { 1e-14 };
                    let ext = (5.0 * self.min_move()).max(r.min_value().abs() * rel);
                    r = PriceRange::new(r.min_value() - ext, r.max_value() + ext);
                    if self.is_log() {
                        r = convert_price_range_to_log(&r, &self.log_formula);
                    }
                }
                if self.is_log() {
                    let raw = convert_price_range_from_log(&r, &self.log_formula);
                    let f = log_formula_for_price_range(Some(&raw));
                    if f != self.log_formula {
                        self.log_formula = f;
                        r = convert_price_range_to_log(&raw, &f);
                    }
                }
                self.price_range = Some(r);
            }
            None => {
                if self.price_range.is_none() {
                    self.price_range = Some(PriceRange::new(-0.5, 0.5));
                    self.log_formula = log_formula_for_price_range(None);
                }
            }
        }
    }
}
