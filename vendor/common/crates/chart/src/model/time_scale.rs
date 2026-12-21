//! src/model/time-scale.ts（算圖用的部分），加上 ChartModel.updateTimeScale 和 DataLayer 對單一數列時間點的處理。
//! 動畫、conflation、ignoreWhitespaceIndices、rightOffsetPixels 還沒搬。

use super::horz_scale_time::*;
use super::tick_marks::TickMarks;
use crate::helpers::{js, mathex::clamp};

const DEFAULT_TICK_MARK_MAX_CHARACTER_LENGTH: f64 = 8.0;
const MIN_VISIBLE_BARS_COUNT: f64 = 2.0;

/// HorzScaleOptions 裡影響算圖的欄位；預設值同 time-scale-options-defaults.ts。
#[derive(Clone, Debug)]
pub struct TimeScaleOptions {
    pub right_offset: f64,
    pub bar_spacing: f64,
    pub min_bar_spacing: f64,
    pub max_bar_spacing: f64,
    pub fix_left_edge: bool,
    pub fix_right_edge: bool,
    pub lock_visible_time_range_on_resize: bool,
    pub right_bar_stays_on_scroll: bool,
    pub time_visible: bool,
    pub seconds_visible: bool,
    pub shift_visible_range_on_new_bar: bool,
    pub allow_shift_visible_range_on_whitespace_replacement: bool,
    pub tick_mark_max_character_length: Option<f64>,
    pub uniform_distribution: bool,
    /// handleScroll／handleScale 全關（_isAllScalingAndScrollingDisabled）。
    /// tickMarkFormatter（回 None 的照預設）
    pub tick_mark_formatter: Option<TickMarkFormatter>,
    pub all_scaling_and_scrolling_disabled: bool,
    /// 畫不畫時間軸（多張圖上下排時，只有最下面那張畫）
    pub visible: bool,
    pub border_visible: bool,
    pub border_color: String,
    pub ticks_visible: bool,
    pub allow_bold_labels: bool,
    /// 某個月第一個刻度是日期時改印月份（年不同印年）：月初那根的月刻度太擠被丟掉時（春節後的 3 月），
    /// lightweight-charts 會印成日期。預設開（jay 2026-12-02 定網站和 App 一起改）；false＝lightweight-charts 原樣
    pub month_on_first_tick: bool,
    /// 類別軸用（`category_axis`）：每個時間點的刻度權重都一樣，不看月初、年初，刻度就是從第一格起每 N 格標一個、
    /// 都不粗體。在 `set_times` 之前設好。預設 false＝lightweight-charts 原樣
    pub uniform_tick_marks: bool,
}

impl Default for TimeScaleOptions {
    fn default() -> Self {
        Self {
            right_offset: 0.0,
            bar_spacing: 6.0,
            min_bar_spacing: 0.5,
            max_bar_spacing: 0.0,
            fix_left_edge: false,
            fix_right_edge: false,
            lock_visible_time_range_on_resize: false,
            right_bar_stays_on_scroll: false,
            time_visible: false,
            seconds_visible: true,
            shift_visible_range_on_new_bar: true,
            allow_shift_visible_range_on_whitespace_replacement: false,
            tick_mark_max_character_length: None,
            uniform_distribution: false,
            tick_mark_formatter: None,
            all_scaling_and_scrolling_disabled: false,
            visible: true,
            border_visible: true,
            border_color: "#2B2B43".into(),
            ticks_visible: false,
            allow_bold_labels: true,
            month_on_first_tick: true,
            uniform_tick_marks: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TimeMark {
    pub need_align_coordinate: bool,
    pub coord: f64,
    pub label: String,
    pub weight: u32,
}

#[derive(Clone, Debug)]
pub struct TimeScale {
    options: TimeScaleOptions,
    font_size: f64,
    locale: Locale,
    width: f64,
    base_index: Option<i64>,
    right_offset: f64,
    bar_spacing: f64,
    points: Vec<TimeScalePoint>,
    tick_marks: TickMarks,
    /// (rightOffset, barSpacing) 拖曳開始時的狀態
    transition_start: Option<(f64, f64)>,
    scroll_start: Option<f64>,
    scale_start: Option<f64>,
}

impl TimeScale {
    pub fn new(options: TimeScaleOptions, font_size: f64, locale: Locale) -> Self {
        let mut tick_marks = TickMarks::default();
        tick_marks.set_uniform_distribution(options.uniform_distribution);
        Self {
            right_offset: options.right_offset,
            bar_spacing: options.bar_spacing,
            options,
            font_size,
            locale,
            width: 0.0,
            base_index: None,
            points: Vec::new(),
            tick_marks,
            transition_start: None,
            scroll_start: None,
            scale_start: None,
        }
    }

    pub fn options(&self) -> &TimeScaleOptions {
        &self.options
    }
    /// 右緣要不要釘在最後一根（fixRightEdge）：分時圖補了到收盤的空白格時要關掉，不然畫面到不了 13:30
    pub fn set_fix_right_edge(&mut self, on: bool) {
        self.options.fix_right_edge = on;
    }
    pub(crate) fn set_visible(&mut self, visible: bool) {
        self.options.visible = visible;
    }
    pub(crate) fn set_border_color(&mut self, color: &str) {
        self.options.border_color = color.into();
    }
    pub fn points(&self) -> &[TimeScalePoint] {
        &self.points
    }
    pub fn width(&self) -> f64 {
        self.width
    }
    pub fn bar_spacing(&self) -> f64 {
        self.bar_spacing
    }
    pub fn right_offset(&self) -> f64 {
        self.right_offset
    }
    pub fn base_index(&self) -> i64 {
        self.base_index.unwrap_or(0)
    }
    pub fn is_empty(&self) -> bool {
        self.width == 0.0 || self.points.is_empty() || self.base_index.is_none()
    }
    pub fn index_to_time(&self, index: i64) -> Option<HorzTime> {
        usize::try_from(index)
            .ok()
            .and_then(|i| self.points.get(i))
            .map(|p| p.time)
    }

    fn first_index(&self) -> Option<i64> {
        if self.points.is_empty() {
            None
        } else {
            Some(0)
        }
    }
    fn last_index(&self) -> Option<i64> {
        if self.points.is_empty() {
            None
        } else {
            Some(self.points.len() as i64 - 1)
        }
    }

    pub fn visible_logical_range(&self) -> Option<(f64, f64)> {
        if self.is_empty() {
            return None;
        }
        let bars = self.width / self.bar_spacing;
        let right = self.right_offset + self.base_index() as f64;
        Some((right - bars + 1.0, right))
    }

    pub fn visible_strict_range(&self) -> Option<(i64, i64)> {
        self.visible_logical_range()
            .map(|(l, r)| (l.floor() as i64, r.ceil() as i64))
    }

    pub fn set_width(&mut self, new_width: f64) {
        if !new_width.is_finite() || new_width <= 0.0 || self.width == new_width {
            return;
        }
        let prev = self.visible_logical_range();
        let old = self.width;
        self.width = new_width;
        if self.options.lock_visible_time_range_on_resize && old != 0.0 {
            self.bar_spacing = self.bar_spacing * new_width / old;
        }
        if self.options.fix_left_edge {
            if let Some((l, _)) = prev {
                if l <= 0.0 {
                    let delta = old - new_width;
                    self.right_offset -= js::round(delta / self.bar_spacing) + 1.0;
                }
            }
        }
        self.correct_bar_spacing();
        self.correct_offset();
    }

    pub fn index_to_coordinate(&self, index: i64) -> f64 {
        if self.is_empty() {
            return 0.0;
        }
        self.index_to_coordinate_f(index as f64)
    }

    /// indexesToCoordinates 的單一值版本（不檢查 isEmpty）。
    pub fn index_to_coordinate_f(&self, index: f64) -> f64 {
        let delta_from_right = self.base_index() as f64 + self.right_offset - index;
        self.width - (delta_from_right + 0.5) * self.bar_spacing - 1.0
    }

    pub fn coordinate_to_index(&self, x: f64) -> i64 {
        self.coordinate_to_float_index(x).ceil() as i64
    }

    fn coordinate_to_float_index(&self, x: f64) -> f64 {
        let delta_from_right = (self.width - 1.0 - x) / self.bar_spacing;
        let index = self.base_index() as f64 + self.right_offset - delta_from_right;
        js::round(index * 1000000.0) / 1000000.0
    }

    pub fn set_right_offset(&mut self, offset: f64) {
        self.right_offset = offset;
        self.correct_offset();
    }

    pub fn shift_right_offset(&mut self, delta: f64) {
        if let Some(ts) = self.transition_start.as_mut() {
            ts.0 -= delta;
        }
        self.set_right_offset(self.right_offset - delta);
    }

    pub fn set_bar_spacing(&mut self, v: f64) {
        self.set_bar_spacing_impl(v);
        self.correct_offset();
    }

    fn set_bar_spacing_impl(&mut self, v: f64) {
        self.bar_spacing = v;
        self.correct_bar_spacing();
    }

    pub fn set_base_index(&mut self, base: Option<i64>) {
        self.base_index = base;
        self.correct_offset();
        self.do_fix_left_edge();
    }

    pub fn restore_default(&mut self) {
        self.set_bar_spacing(self.options.bar_spacing);
        self.set_right_offset(self.options.right_offset);
    }

    pub fn zoom(&mut self, zoom_point: f64, scale: f64) {
        let float_index = self.coordinate_to_float_index(zoom_point);
        let bs = self.bar_spacing;
        self.set_bar_spacing(bs + scale * (bs / 10.0));
        if !self.options.right_bar_stays_on_scroll {
            self.set_right_offset(
                self.right_offset + (float_index - self.coordinate_to_float_index(zoom_point)),
            );
        }
    }

    /// ChartModel.zoomTime
    pub fn zoom_time(&mut self, x: f64, scale: f64) {
        if self.is_empty() || scale == 0.0 {
            return;
        }
        self.zoom(x.min(self.width).max(1.0), scale);
    }

    pub fn start_scale(&mut self, x: f64) {
        if self.scroll_start.is_some() {
            self.end_scroll();
        }
        if self.scale_start.is_some() || self.transition_start.is_some() || self.is_empty() {
            return;
        }
        self.scale_start = Some(x);
        self.transition_start = Some((self.right_offset, self.bar_spacing));
    }

    pub fn scale_to(&mut self, x: f64) {
        let Some((_, bs)) = self.transition_start else {
            return;
        };
        let start_len = clamp(self.width - x, 0.0, self.width);
        let cur_len = clamp(self.width - self.scale_start.unwrap(), 0.0, self.width);
        if start_len == 0.0 || cur_len == 0.0 {
            return;
        }
        self.set_bar_spacing(bs * start_len / cur_len);
    }

    pub fn end_scale(&mut self) {
        if self.scale_start.take().is_some() {
            self.transition_start = None;
        }
    }

    pub fn start_scroll(&mut self, x: f64) {
        if self.scroll_start.is_some() || self.transition_start.is_some() || self.is_empty() {
            return;
        }
        self.scroll_start = Some(x);
        self.transition_start = Some((self.right_offset, self.bar_spacing));
    }

    pub fn scroll_to(&mut self, x: f64) {
        let Some(start) = self.scroll_start else {
            return;
        };
        let shift = (start - x) / self.bar_spacing;
        self.right_offset = self.transition_start.unwrap().0 + shift;
        self.correct_offset();
    }

    pub fn end_scroll(&mut self) {
        if self.scroll_start.take().is_some() {
            self.transition_start = None;
        }
    }

    /// TimeScale.update
    pub fn update(&mut self, points: Vec<TimeScalePoint>, first_changed: usize) {
        self.points = points;
        self.tick_marks
            .set_time_scale_points(&self.points, first_changed);
        self.correct_offset();
    }

    /// setVisibleRange（range 是 [left, right]，可以不是整數）
    pub fn set_visible_range(&mut self, left: f64, right: f64, apply_default_offset: bool) {
        let length = right - left + 1.0;
        self.set_bar_spacing_impl(self.width / length);
        self.right_offset = right - self.base_index() as f64;
        if apply_default_offset {
            self.right_offset = self.options.right_offset;
        }
        self.correct_offset();
    }

    pub fn fit_content(&mut self) {
        let (Some(first), Some(last)) = (self.first_index(), self.last_index()) else {
            return;
        };
        let right_offset_bars = self.options.right_offset;
        self.set_visible_range(first as f64, last as f64 + right_offset_bars, true);
    }

    /// timeToIndex：時間在第幾根；不在資料上時 find_nearest 取右邊最近的（比最後一根晚就取最後一根）
    pub fn time_to_index(&self, time: HorzTime, find_nearest: bool) -> Option<i64> {
        let last = self.points.last()?;
        let key = time.timestamp();
        if key > last.time.timestamp() {
            return find_nearest.then(|| self.points.len() as i64 - 1);
        }
        let i = self.points.partition_point(|p| p.time.timestamp() < key);
        if key < self.points[i].time.timestamp() && !find_nearest {
            return None;
        }
        Some(i as i64)
    }

    /// TimeScaleApi.setVisibleRange：依時間設可見範圍（網站的 1M、6M… 按鈕）
    pub fn set_visible_time_range(&mut self, from: HorzTime, to: HorzTime) {
        if let (Some(a), Some(b)) = (self.time_to_index(from, true), self.time_to_index(to, true)) {
            self.set_logical_range(a as f64, b as f64);
        }
    }

    pub fn set_logical_range(&mut self, from: f64, to: f64) {
        self.set_visible_range(from, to, false);
    }

    fn correct_bar_spacing(&mut self) {
        self.bar_spacing = clamp(
            self.bar_spacing,
            self.min_bar_spacing(),
            self.max_bar_spacing(),
        );
    }

    fn max_bar_spacing(&self) -> f64 {
        if self.options.max_bar_spacing > 0.0 {
            self.options.max_bar_spacing
        } else {
            self.width * 0.5
        }
    }

    fn min_bar_spacing(&self) -> f64 {
        if self.options.fix_left_edge && self.options.fix_right_edge && !self.points.is_empty() {
            return self.width / self.points.len() as f64;
        }
        self.options.min_bar_spacing
    }

    fn correct_offset(&mut self) {
        if let Some(min) = self.min_right_offset() {
            if self.right_offset < min {
                self.right_offset = min;
            }
        }
        let max = self.max_right_offset();
        if self.right_offset > max {
            self.right_offset = max;
        }
    }

    fn bars_estimation_min(&self) -> f64 {
        MIN_VISIBLE_BARS_COUNT
            .min(self.points.len() as f64)
            .min(self.width / self.bar_spacing)
    }

    fn min_right_offset(&self) -> Option<f64> {
        let first = self.first_index()?;
        let base = self.base_index?;
        let est = if self.options.fix_left_edge {
            self.width / self.bar_spacing
        } else {
            self.bars_estimation_min()
        };
        Some((first - base - 1) as f64 + est)
    }

    fn max_right_offset(&self) -> f64 {
        if self.options.fix_right_edge {
            0.0
        } else {
            self.width / self.bar_spacing - self.bars_estimation_min()
        }
    }

    fn do_fix_left_edge(&mut self) {
        if !self.options.fix_left_edge {
            return;
        }
        let Some(first) = self.first_index() else {
            return;
        };
        let Some((left, _)) = self.visible_strict_range() else {
            return;
        };
        let delta = left - first;
        if delta < 0 {
            self.set_right_offset(self.right_offset - delta as f64 - 1.0);
        }
        self.correct_bar_spacing();
    }

    pub fn marks(&self) -> Vec<TimeMark> {
        if self.is_empty() {
            return Vec::new();
        }
        let spacing = self.bar_spacing;
        let pixels_per_8_chars = (self.font_size + 4.0) * 5.0;
        let pixels_per_char = pixels_per_8_chars / DEFAULT_TICK_MARK_MAX_CHARACTER_LENGTH;
        let max_label_width = pixels_per_char
            * self
                .options
                .tick_mark_max_character_length
                .filter(|v| *v != 0.0)
                .unwrap_or(DEFAULT_TICK_MARK_MAX_CHARACTER_LENGTH);
        let index_per_label = js::round(max_label_width / spacing);
        let (left, right) = self.visible_strict_range().unwrap();
        let (left, right) = (left as f64, right as f64);
        let first_bar = left.max(left - index_per_label);
        let last_bar = right.max(right - index_per_label);
        let items = self.tick_marks.build(spacing, max_label_width);
        let earliest_second = self.first_index().unwrap() as f64 + index_per_label;
        let second_last = self.last_index().unwrap() as f64 - index_per_label;
        let all_disabled = self.options.all_scaling_and_scrolling_disabled;
        let left_fixed = self.options.fix_left_edge || all_disabled;
        let right_fixed = self.options.fix_right_edge || all_disabled;
        let ym = |t: &HorzTime| civil_from_timestamp(t.timestamp());
        items
            .iter()
            .enumerate()
            .filter(|(_, tm)| first_bar <= tm.index as f64 && tm.index as f64 <= last_bar)
            .map(|(k, tm)| {
                let idx = tm.index as f64;
                let need_align = if self.bar_spacing > max_label_width / 2.0 && !all_disabled {
                    false
                } else {
                    (left_fixed && idx <= earliest_second) || (right_fixed && idx >= second_last)
                };
                TimeMark {
                    need_align_coordinate: need_align,
                    coord: self.index_to_coordinate(tm.index),
                    label: {
                        let mut ty = weight_to_tick_mark_type(
                            tm.weight,
                            self.options.time_visible,
                            self.options.seconds_visible,
                        );
                        if self.options.month_on_first_tick
                            && ty == TickMarkType::DayOfMonth
                            && k > 0
                        {
                            let ((y, m, ..), (py, pm, ..)) = (ym(&tm.time), ym(&items[k - 1].time));
                            if y != py {
                                ty = TickMarkType::Year;
                            } else if m != pm {
                                ty = TickMarkType::Month;
                            }
                        }
                        self.options
                            .tick_mark_formatter
                            .as_ref()
                            .and_then(|f| (f.0)(&tm.time, ty))
                            .unwrap_or_else(|| {
                                default_tick_mark_formatter(&tm.time, ty, self.locale)
                            })
                    },
                    weight: tm.weight,
                }
            })
            .collect()
    }

    /// ChartModel.updateTimeScale
    fn update_time_scale(
        &mut self,
        new_base: Option<i64>,
        new_points: Option<(Vec<TimeScalePoint>, usize)>,
    ) {
        let old_first = self.index_to_time(0);
        let replaced_existing_whitespace = new_points.is_none();
        if let Some((mut p, first_changed)) = new_points {
            if self.options.uniform_tick_marks {
                p.iter_mut().for_each(|p| p.weight = weight::DAY);
            }
            self.update(p, first_changed);
        }
        let new_first = self.index_to_time(0);
        let current_base = self.base_index();
        let visible = self.visible_strict_range();
        if let (Some((l, r)), Some(old_first), Some(new_first)) = (visible, old_first, new_first) {
            let last_visible = l <= current_base && current_base <= r;
            let left_shift = old_first.timestamp() > new_first.timestamp();
            let added = new_base.is_some_and(|b| b > current_base);
            let added_to_right = added && !left_shift;
            let need_shift = last_visible
                && (!replaced_existing_whitespace
                    || self
                        .options
                        .allow_shift_visible_range_on_whitespace_replacement)
                && self.options.shift_visible_range_on_new_bar;
            if added_to_right && !need_shift {
                let nb = new_base.unwrap();
                self.set_base_index(Some(nb));
                self.shift_right_offset((nb - current_base) as f64);
                return;
            }
        }
        self.set_base_index(new_base);
    }

    /// 單一數列 setData（時間要由小到大、不重複）：DataLayer.setSeriesData＋updateTimeScale。
    pub fn set_series_times(&mut self, times: &[HorzTime]) {
        let base = if times.is_empty() {
            None
        } else {
            Some(times.len() as i64 - 1)
        };
        self.set_points(times, base);
    }

    /// 數列後面帶 whitespace：時間點全放，基準索引是最後一個有值的（DataLayer._getBaseIndex 不算 whitespace）
    pub fn set_series_times_with_base(&mut self, times: &[HorzTime], base: Option<i64>) {
        self.set_points(times, base);
    }

    /// 只有時間點、還沒有值（lightweight-charts 只放 whitespace 的數列）：基準索引是 0
    /// （DataLayer._getBaseIndex 有數列就從 0 起算，數列沒有值也一樣），畫面停在第一根。
    pub fn set_times_without_data(&mut self, times: &[HorzTime]) {
        self.set_points(times, Some(0));
    }

    /// 數列放了值之後，基準索引（最後一個有值的時間點）跟著變（ChartModel.updateTimeScale，時間點不變）
    pub fn set_base(&mut self, base: Option<i64>) {
        self.update_time_scale(base, None);
    }

    fn set_points(&mut self, times: &[HorzTime], new_base: Option<i64>) {
        let mut pts: Vec<TimeScalePoint> = times
            .iter()
            .map(|t| TimeScalePoint {
                time: *t,
                weight: 0,
            })
            .collect();
        let mut first_changed: Option<usize> = None;
        let common = self.points.len().min(pts.len());
        for (i, (old, new)) in self.points.iter().zip(pts.iter_mut()).enumerate() {
            if old.time.timestamp() != new.time.timestamp() {
                first_changed = Some(i);
                break;
            }
            new.weight = old.weight;
        }
        if first_changed.is_none() && self.points.len() != pts.len() {
            first_changed = Some(common);
        }
        match first_changed {
            None => {
                self.points = pts;
                self.update_time_scale(new_base, None);
            }
            Some(fc) => {
                fill_weights_for_points(&mut pts, fc);
                self.update_time_scale(new_base, Some((pts, fc)));
            }
        }
    }

    /// 單一數列 update(bar)：時間相同就是更新最後一根，比較新就是加一根。
    pub fn update_series_time(&mut self, time: HorzTime) {
        let key = time.timestamp();
        let last = self.points.last().map(|p| p.time.timestamp());
        assert!(last.is_none_or(|l| key >= l), "Cannot update oldest data");
        if last == Some(key) {
            let base = Some(self.points.len() as i64 - 1);
            self.update_time_scale(base, None);
            return;
        }
        let mut pts = self.points.clone();
        let insert = pts.len();
        pts.push(TimeScalePoint { time, weight: 0 });
        fill_weights_for_points(&mut pts, insert);
        let base = Some(pts.len() as i64 - 1);
        self.update_time_scale(base, Some((pts, insert)));
    }
}
