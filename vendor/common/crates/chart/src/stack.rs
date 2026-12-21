//! 一張圖多個 pane（lightweight-charts 的 addSeries(…, paneIndex)；網站技術分析頁的 RSI／MACD／KD 副圖）。
//! 做法：每個 pane 是一張 `Chart`，疊起來共用一個時間軸（狀態以 pane 0 為準）。
//! 價格軸寬取各 pane 最寬的，只有最下面那張畫時間軸，pane 之間 1px 分隔線（ChartWidget._adjustSizeImpl）。
//! 座標都是整個 stack 的 CSS 像素：x 從圖區左邊、y 從最上面那個 pane 的上緣算。

use crate::chart::{Chart, CrosshairMode, CursorFrame, Frame, Source};
use crate::model::horz_scale_time::HorzTime;
use crate::render::svg::Layer;
use crate::render::Prim;

/// pane 之間分隔線的高（SEPARATOR_HEIGHT）
pub const SEPARATOR_HEIGHT: f64 = 1.0;

pub struct ChartStack {
    charts: Vec<Chart>,
    stretch: Vec<f64>,
    width: f64,
    height: f64,
    /// 整個 stack 畫不畫時間軸（取自主圖的 time_scale.visible）
    time_axis_visible: bool,
    crosshair_pane: Option<usize>,
    /// 正在拖的分隔線（PaneSeparator._resizeInfo）
    resize: Option<SeparatorDrag>,
    /// layout.panes.separatorColor（lightweight-charts 預設 #E0E3EB；網站用 themeColors.separator）
    pub separator_color: String,
}

/// 拖分隔線時記的（PaneSeparator._mouseDownEvent）：上面 pane 的編號、按下的 y、那時的 stretch
struct SeparatorDrag {
    top: usize,
    start_y: f64,
    prev_top: f64,
    total: f64,
    px: f64,
    min: f64,
}

/// 一個 pane 畫出來的東西；`top` 是這個 pane 在 stack 裡的 y。最下面那個的 frame 才有時間軸。
#[derive(Clone, Debug)]
pub struct PaneFrame {
    pub top: f64,
    pub frame: Frame,
}

#[derive(Clone, Debug)]
pub struct StackFrame {
    pub panes: Vec<PaneFrame>,
    /// 每條分隔線的 y（高 SEPARATOR_HEIGHT、寬是整張圖，含價格軸）
    pub separators: Vec<f64>,
}

impl StackFrame {
    /// 整張圖寫成 SVG（存 PNG、複製到剪貼簿用）。各層照電腦版 paint 的順序和裁切疊；`sep` 是分隔線色；
    /// `extra` 是呼叫端自己畫在圖上的東西（資訊列的字），座標從整張圖左上角、bitmap 像素，畫在最上面
    pub fn svg(&self, pr: f64, bg: &str, sep: &str, extra: &[Prim]) -> String {
        let Some(last) = self.panes.last() else {
            return crate::render::svg::svg(0.0, 0.0, pr, bg, &[]);
        };
        let l = &last.frame.layout;
        let (w, h) = (
            l.left_axis_width + l.pane_width + l.price_axis_width,
            last.top + l.pane_height + l.time_axis_height,
        );
        let seps: Vec<Prim> = (self.separators.iter())
            .map(|&y| Prim::Rect {
                x: 0.0,
                y: y * pr,
                w: w * pr,
                h: SEPARATOR_HEIGHT * pr,
                color: sep.into(),
            })
            .collect();
        let mut layers = Vec::new();
        for pf in &self.panes {
            let (fr, t) = (&pf.frame, pf.top);
            let l = &fr.layout;
            let (pw, ph, aw, ah, lw) = (
                l.pane_width,
                l.pane_height,
                l.price_axis_width,
                l.time_axis_height,
                l.left_axis_width,
            );
            // (原點 x, 裁切起點 x, y, 寬, 高, 圖形)：同 qt-desktop chart.rs paint
            let list = [
                (lw, lw, t, pw, ph, &fr.pane),
                (lw + pw, lw + pw, t, aw, ph, &fr.price_axis),
                (0.0, 0.0, t, lw, ph, &fr.left_axis),
                (lw, lw, t + ph, pw, ah, &fr.time_axis),
                (lw, 0.0, t, lw + pw + aw, ph, &fr.overlay),
                (lw, lw, t, pw, ph, &fr.pane_top),
                (lw + pw, lw + pw, t, aw, ph, &fr.price_axis_top),
                (0.0, 0.0, t, lw, ph, &fr.left_axis_top),
                (lw, lw, t + ph, pw, ah, &fr.time_axis_top),
            ];
            layers.extend(list.into_iter().map(|(x, mx, y, cw, ch, prims)| Layer {
                origin: (x, y),
                clip: (mx, y, cw, ch),
                prims,
            }));
        }
        for prims in [&seps[..], extra] {
            layers.push(Layer {
                origin: (0.0, 0.0),
                clip: (0.0, 0.0, w, h),
                prims,
            });
        }
        crate::render::svg::svg(w, h, pr, bg, &layers)
    }
}

impl ChartStack {
    /// 主圖當 pane 0（stretch 2，跟 lightweight-charts 一樣）；大小用主圖建立時給的
    pub fn new(main: Chart, width: f64, height: f64) -> Self {
        let time_axis_visible = main.time_scale().options().visible;
        Self {
            charts: vec![main],
            stretch: vec![2.0],
            width: crate::chart::suggest_chart_size(width),
            height: crate::chart::suggest_chart_size(height),
            time_axis_visible,
            crosshair_pane: None,
            resize: None,
            separator_color: "#E0E3EB".into(),
        }
    }

    /// 加在最下面，回傳 pane 的編號。副圖用 `set_times`＋線、直方圖；時間點要跟主圖一樣。
    pub fn add_pane(&mut self, chart: Chart, stretch: f64) -> usize {
        self.charts.push(chart);
        self.stretch.push(stretch);
        self.charts.len() - 1
    }

    /// 游標在哪條分隔線的拖曳把手上（PaneSeparator 的把手：線上 4px 到線下 4px，共 9px），回它上面那個 pane 的編號。
    /// layout.panes.enableResize 由 App 決定要不要用；照上一次 render 的版面
    pub fn separator_at(&self, y: f64) -> Option<usize> {
        let tops = self.tops();
        (1..tops.len())
            .find(|&k| {
                let sep = tops[k] - SEPARATOR_HEIGHT;
                y >= sep - 4.0 && y < sep + 5.0
            })
            .map(|k| k - 1)
    }

    /// 按下分隔線（`separator_at` 回的編號）：兩個 pane 已經都不到 30px 就不能拖
    pub fn separator_drag_start(&mut self, top: usize, y: f64) {
        self.resize = None;
        if top + 1 >= self.charts.len() {
            return;
        }
        let total = self.stretch[top] + self.stretch[top + 1];
        let height =
            self.charts[top].layout().pane_height + self.charts[top + 1].layout().pane_height;
        if height <= 0.0 {
            return;
        }
        let px = total / height;
        let min = 30.0 * px;
        if total <= min * 2.0 {
            return;
        }
        self.resize = Some(SeparatorDrag {
            top,
            start_y: y,
            prev_top: self.stretch[top],
            total,
            px,
            min,
        });
    }

    /// 拖的時候：上面 pane 照位移變高變矮（夾在 30px 到兩個加起來減 30px），下面的補差額；下次 render 套上
    pub fn separator_drag_move(&mut self, y: f64) {
        let Some(r) = &self.resize else {
            return;
        };
        let up = (r.prev_top + (y - r.start_y) * r.px).clamp(r.min, r.total - r.min);
        self.stretch[r.top] = up;
        self.stretch[r.top + 1] = r.total - up;
    }

    pub fn separator_drag_end(&mut self) {
        self.resize = None;
    }

    /// 拿掉 pane（主圖 0 不能拿）
    pub fn remove_pane(&mut self, i: usize) {
        if i == 0 || i >= self.charts.len() {
            return;
        }
        self.charts.remove(i);
        self.stretch.remove(i);
        self.crosshair_pane = None;
    }

    /// y 在哪個 pane（分隔線算上面那個；照上一次 render 的版面）。拖副圖換位置時找放下去的地方用
    pub fn pane_at(&self, y: f64) -> usize {
        self.locate(y).0
    }

    /// 副圖換位置（LWC pane.moveTo，網站技術頁拖把手重排）：把 `from` 移到 `to`，中間的順移，高度比例跟著 pane 走。
    /// 主圖 0 管時間軸，不能動、也不能被擠開；編號不對或沒動回 false
    pub fn move_pane(&mut self, from: usize, to: usize) -> bool {
        let n = self.charts.len();
        if from == 0 || to == 0 || from >= n || to >= n || from == to {
            return false;
        }
        let c = self.charts.remove(from);
        self.charts.insert(to, c);
        let s = self.stretch.remove(from);
        self.stretch.insert(to, s);
        self.crosshair_pane = None;
        self.resize = None;
        true
    }

    pub fn set_stretch(&mut self, i: usize, stretch: f64) {
        self.stretch[i] = stretch;
    }

    /// pane.setHeight（ChartModel.changePanesHeight）：照上次畫的高度把 pane `i` 改成 `height` px（夾在 30 和
    /// 總高 − 30×其他 pane 數之間），差的高度由其他 pane 平均分攤（各最少 30），再全部換成 stretch——之後改大小照比例變。
    /// 要先畫過一次；只有一個 pane 不做事
    pub fn set_pane_height(&mut self, i: usize, height: f64) {
        const MIN_PANE_HEIGHT: f64 = 30.0;
        let n = self.charts.len();
        if n < 2 || i >= n {
            return;
        }
        let heights: Vec<f64> = self.charts.iter().map(|c| c.layout().pane_height).collect();
        let total_h: f64 = heights.iter().sum();
        if total_h <= 0.0 {
            return;
        }
        let max_h = total_h - MIN_PANE_HEIGHT * (n - 1) as f64;
        let height = height.max(MIN_PANE_HEIGHT).min(max_h);
        let px = self.stretch.iter().sum::<f64>() / total_h;
        self.stretch[i] = height * px;
        let mut change = height - heights[i];
        let mut count = (n - 1) as f64;
        for (k, &h) in heights.iter().enumerate() {
            if k == i {
                continue;
            }
            let nh = (h - change / count).max(30.0).min(max_h);
            change -= h - nh;
            count -= 1.0;
            self.stretch[k] = nh * px;
        }
    }
    pub fn len(&self) -> usize {
        self.charts.len()
    }
    pub fn is_empty(&self) -> bool {
        false
    }
    pub fn pane(&self, i: usize) -> &Chart {
        &self.charts[i]
    }
    /// 改資料、線、價格線用。時間軸操作（捲動、縮放、fit）要經過 stack，不然各 pane 會對不齊。
    pub fn pane_mut(&mut self, i: usize) -> &mut Chart {
        &mut self.charts[i]
    }
    pub fn resize(&mut self, width: f64, height: f64) {
        self.width = crate::chart::suggest_chart_size(width);
        self.height = crate::chart::suggest_chart_size(height);
    }

    // ── 時間軸（交給主圖，畫的時候同步給其他 pane）──
    pub fn fit_content(&mut self) {
        self.charts[0].fit_content();
    }
    pub fn set_visible_logical_range(&mut self, from: f64, to: f64) {
        self.charts[0].set_visible_logical_range(from, to);
    }
    /// 依時間設可見範圍（網站 1M、6M… 按鈕）；同其他範圍設定交給第一個 pane，算圖時同步
    pub fn set_visible_time_range(&mut self, from: HorzTime, to: HorzTime) {
        self.charts[0].set_visible_time_range(from, to);
    }
    pub fn scroll_to_position(&mut self, position: f64) {
        self.charts[0].scroll_to_position(position);
    }
    pub fn set_bar_spacing(&mut self, v: f64) {
        self.charts[0].set_bar_spacing(v);
    }
    pub fn reset_time_scale(&mut self) {
        self.charts[0].reset_time_scale();
    }

    /// 各 pane 的上緣 y 和高（照上一次 render 的版面）
    fn tops(&self) -> Vec<f64> {
        let mut y = 0.0;
        self.charts
            .iter()
            .map(|c| {
                let top = y;
                y += c.layout().pane_height + SEPARATOR_HEIGHT;
                top
            })
            .collect()
    }

    /// y 在哪個 pane（分隔線算上面那個），回傳 (pane, pane 內的 y)
    fn locate(&self, y: f64) -> (usize, f64) {
        let tops = self.tops();
        let k = tops.iter().rposition(|&t| t <= y).unwrap_or(0);
        (k, y - tops[k])
    }

    /// 時間軸狀態從 pane `from` 抄給其他 pane
    fn sync_time_scale(&mut self, from: usize) {
        let ts = self.charts[from].time_scale().clone();
        for (i, c) in self.charts.iter_mut().enumerate() {
            if i != from {
                c.copy_time_scale(&ts);
            }
        }
    }

    // ── 滑鼠 ──

    /// 滾輪（整張圖一起）
    pub fn wheel(&mut self, x: f64, delta_x: f64, delta_y: f64) {
        self.charts[0].wheel(x, delta_x, delta_y);
        self.sync_time_scale(0);
    }
    pub fn pinch_start(&mut self) {
        self.charts[0].pinch_start();
    }
    pub fn pinch(&mut self, x: f64, scale: f64) {
        self.charts[0].pinch(x, scale);
        self.sync_time_scale(0);
    }
    pub fn pane_drag_start(&mut self, x: f64, y: f64) {
        let (k, py) = self.locate(y);
        self.charts[k].pane_drag_start(x, py);
        self.sync_time_scale(k);
    }
    /// 拖曳中：價格只動按下去的那個 pane
    pub fn pane_drag_move(&mut self, pane: usize, x: f64, y: f64) {
        let py = y - self.tops()[pane];
        self.charts[pane].pane_drag_move(x, py);
        self.sync_time_scale(pane);
    }
    pub fn pane_drag_end(&mut self, pane: usize) {
        self.charts[pane].pane_drag_end();
        self.sync_time_scale(pane);
    }
    /// 拖曳價格軸（y 是 stack 座標），回傳按到的 pane，move／end 用它
    pub fn price_axis_drag_start(&mut self, y: f64) -> usize {
        let (k, py) = self.locate(y);
        self.charts[k].price_axis_drag_start(py);
        k
    }
    pub fn price_axis_drag_move(&mut self, pane: usize, y: f64) {
        let py = y - self.tops()[pane];
        self.charts[pane].price_axis_drag_move(py);
    }
    pub fn price_axis_drag_end(&mut self, pane: usize) {
        self.charts[pane].price_axis_drag_end();
    }
    pub fn reset_price_scale(&mut self, pane: usize) {
        self.charts[pane].reset_price_scale();
    }
    /// 左軸的拖曳、雙擊（同上）
    pub fn left_axis_drag_start(&mut self, y: f64) -> usize {
        let (k, py) = self.locate(y);
        self.charts[k].left_axis_drag_start(py);
        k
    }
    pub fn left_axis_drag_move(&mut self, pane: usize, y: f64) {
        let py = y - self.tops()[pane];
        self.charts[pane].left_axis_drag_move(py);
    }
    pub fn left_axis_drag_end(&mut self, pane: usize) {
        self.charts[pane].left_axis_drag_end();
    }
    pub fn reset_left_price_scale(&mut self, pane: usize) {
        self.charts[pane].reset_left_price_scale();
    }
    pub fn time_axis_drag_start(&mut self, x: f64) {
        self.charts[0].time_axis_drag_start(x);
        self.sync_time_scale(0);
    }
    pub fn time_axis_drag_move(&mut self, x: f64) {
        self.charts[0].time_axis_drag_move(x);
        self.sync_time_scale(0);
    }
    pub fn time_axis_drag_end(&mut self) {
        self.charts[0].time_axis_drag_end();
        self.sync_time_scale(0);
    }

    /// 滑鼠移到 (x, y)：那個 pane 有橫線和價格標籤，其他 pane 只有直線和圓點
    pub fn set_crosshair_position(&mut self, x: f64, y: f64) {
        let (k, py) = self.locate(y);
        self.charts[k].set_crosshair_position(x, py);
        self.crosshair_pane = Some(k);
        match self.charts[k].crosshair_index() {
            Some(index) => {
                for (i, c) in self.charts.iter_mut().enumerate() {
                    if i != k {
                        c.set_crosshair_index(index);
                    }
                }
            }
            None => self.clear_crosshair(),
        }
    }
    /// 每個 pane 一起切十字線模式（主圖、副圖同步）
    pub fn set_crosshair_mode(&mut self, mode: CrosshairMode) {
        for c in &mut self.charts {
            c.set_crosshair_mode(mode);
        }
    }
    pub fn clear_crosshair(&mut self) {
        for c in &mut self.charts {
            c.clear_crosshair();
        }
        self.crosshair_pane = None;
    }
    /// 滑鼠在哪個 pane（`pane(i).hovered()` 拿那根的資料）
    pub fn crosshair_pane(&self) -> Option<usize> {
        self.crosshair_pane
    }

    /// 游標命中哪個 pane 的哪個數列
    pub fn hit_test(&mut self, x: f64, y: f64) -> Option<(usize, Source)> {
        let (k, py) = self.locate(y);
        self.charts[k].hit_test(x, py).map(|s| (k, s))
    }

    /// 只有十字線動時用，跟 Chart::render_cursor 一樣；順序同 pane
    pub fn render_cursor(&self) -> Vec<CursorFrame> {
        self.charts.iter().map(Chart::render_cursor).collect()
    }

    // ── 版面、畫 ──

    /// 各 pane 的高、價格軸寬（ChartWidget._adjustSizeImpl）
    fn settle_layout(&mut self) {
        let n = self.charts.len();
        for (i, c) in self.charts.iter_mut().enumerate() {
            c.set_time_axis_visible(self.time_axis_visible && i == n - 1);
        }
        let tah = self.charts[n - 1].time_axis_optimal_height();
        let other = SEPARATOR_HEIGHT * (n - 1) as f64 + tah;
        let total = if self.height < other {
            0.0
        } else {
            self.height - other
        };
        let stretch_pixels = total / self.stretch.iter().sum::<f64>();
        let dpr = self.charts[0].pixel_ratio();
        let mut acc = 0.0;
        for i in 0..n {
            let h = if i == n - 1 {
                total - acc
            } else {
                (self.stretch[i] * stretch_pixels * dpr).round() / dpr
            }
            .max(2.0);
            acc += h;
            let ch = if i == n - 1 { h + tah } else { h };
            self.charts[i].set_size(self.width, ch);
        }
        let l = self.charts[0].layout();
        let (mut w, mut lw) = (l.price_axis_width, l.left_axis_width);
        self.apply_layout(w, lw);
        for _ in 0..4 {
            let (nw, nlw) = self
                .charts
                .iter_mut()
                .map(|c| {
                    let min = c.price_scale().options().minimum_width;
                    (
                        c.price_axis_optimal_width().max(min),
                        c.left_axis_optimal_width(),
                    )
                })
                .fold((0.0, 0.0), |(a, b), (x, y)| {
                    (f64::max(a, x), f64::max(b, y))
                });
            if (nw, nlw) == (w, lw) {
                break;
            }
            (w, lw) = (nw, nlw);
            self.apply_layout(w, lw);
        }
    }

    /// 左軸寬也取各張最大的（lightweight-charts 一張圖共用左軸寬）
    fn apply_layout(&mut self, price_axis_width: f64, left_axis_width: f64) {
        self.charts[0].apply_layout(price_axis_width, left_axis_width);
        self.sync_time_scale(0);
        // 主圖讓給量價分布多寬，副圖就讓多寬：K 棒上下對齊
        let reserve = self.charts[0].vp_reserve_width();
        for c in &mut self.charts[1..] {
            c.right_reserve = Some(reserve);
            c.apply_layout(price_axis_width, left_axis_width);
        }
    }

    /// 畫一個 frame（Chart::render 的 stack 版）
    pub fn render(&mut self) -> StackFrame {
        self.settle_layout();
        self.charts[0].apply_pending();
        self.sync_time_scale(0);
        self.settle_layout();
        let tops = self.tops();
        let separators = tops[1..].iter().map(|t| t - SEPARATOR_HEIGHT).collect();
        let panes = self
            .charts
            .iter_mut()
            .zip(tops)
            .map(|(c, top)| PaneFrame {
                top,
                frame: c.draw(),
            })
            .collect();
        StackFrame { panes, separators }
    }
}

#[cfg(test)]
mod svg_tests {
    use super::*;
    use crate::chart::Layout;

    fn frame(ph: f64, ah: f64, pane: Vec<Prim>, price_axis: Vec<Prim>) -> Frame {
        let layout = Layout {
            pane_width: 80.0,
            pane_height: ph,
            price_axis_width: 20.0,
            time_axis_height: ah,
            left_axis_width: 0.0,
        };
        Frame {
            layout,
            pane,
            price_axis,
            time_axis: vec![],
            pane_top: vec![],
            price_axis_top: vec![],
            time_axis_top: vec![],
            left_axis: vec![],
            left_axis_top: vec![],
            overlay: vec![],
        }
    }

    fn dot(color: &str) -> Prim {
        Prim::Rect {
            x: 1.0,
            y: 1.0,
            w: 2.0,
            h: 2.0,
            color: color.into(),
        }
    }

    #[test]
    fn svg_stacks_panes_axes_separator_and_extra() {
        // 主圖高 40（沒時間軸）、分隔線在 y=40、副圖從 41 起高 20、時間軸 10：整張 100 × 71
        let f = StackFrame {
            panes: vec![
                PaneFrame {
                    top: 0.0,
                    frame: frame(40.0, 0.0, vec![dot("#a")], vec![dot("#b")]),
                },
                PaneFrame {
                    top: 41.0,
                    frame: frame(20.0, 10.0, vec![dot("#c")], vec![]),
                },
            ],
            separators: vec![40.0],
        };
        let got = f.svg(1.0, "#fff", "#e0e3eb", &[dot("#d")]);
        let want = [
            r##"width="100" height="71""##,
            // 主圖區從 (0,0)、右價格軸從 x=80、副圖區從 y=41
            r##"<rect x="0" y="0" width="80" height="40"/></clipPath><g clip-path="url(#c0)"><g transform="translate(0 0)"><rect x="1" y="1" width="2" height="2" fill="#a"/>"##,
            r##"<rect x="80" y="0" width="20" height="40"/></clipPath><g clip-path="url(#c1)"><g transform="translate(80 0)"><rect x="1" y="1" width="2" height="2" fill="#b"/>"##,
            r##"<rect x="0" y="41" width="80" height="20"/></clipPath><g clip-path="url(#c2)"><g transform="translate(0 41)"><rect x="1" y="1" width="2" height="2" fill="#c"/>"##,
            r##"<rect x="0" y="40" width="100" height="1" fill="#e0e3eb"/>"##,
            r##"<g transform="translate(0 0)"><rect x="1" y="1" width="2" height="2" fill="#d"/></g></g></svg>"##,
        ];
        for w in want {
            assert!(got.contains(w), "少了 {w}\n{got}");
        }
    }
}
