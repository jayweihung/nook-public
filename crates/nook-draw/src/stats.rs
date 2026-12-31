//! 統計圖（介面 §③）：每天分鐘長條 `DailyBars`、一年閱讀日曆 `CalendarHeat`、時間分布 `ShareMap`。輸出 qt-chart 的 Prim（CSS 像素、pr=1）。
//! 數字由後端算好（/wiki/history?daily=、/video_assets/playback?daily=），App 原樣傳 `[(YYYY-MM-DD, 秒)]` 進來。
//! Spark、ProgressRing 直接用 qt-chart 的 sparkline::mini、gauge，不在這裡。
use std::collections::HashMap;

use qt_chart::render::text::{make_font, TextMeasurer};
use qt_chart::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};
use qt_chart::treemap::{Treemap, TreemapItem, TreemapStyle};

/// 小字（日期、月份、最大值）
const SMALL_PX: f64 = 10.0;
/// DailyBars 底下日期那一條、上面最大值那一條的高度
const AXIS_H: f64 = 16.0;
const TOP_H: f64 = 14.0;
/// CalendarHeat 上面月份那一條
pub const MONTH_H: f64 = 14.0;

/// 主題顏色 0xRRGGBB，名字跟 App 的 theme token 一樣
#[derive(Clone, Copy, Debug)]
pub struct Colors {
    pub bg: u32,
    pub fg: u32,
    pub muted: u32,
    pub line: u32,
    pub accent: u32,
}

fn css(c: u32) -> String {
    format!("#{:06x}", c & 0xff_ffff)
}

/// a → b 走 t（0–1）
fn mix(a: u32, b: u32, t: f64) -> u32 {
    let ch = |c: u32, s: u32| ((c >> s) & 0xff) as f64;
    [16, 8, 0].iter().fold(0, |acc, &s| {
        acc | (((ch(a, s) + (ch(b, s) - ch(a, s)) * t).round() as u32) << s)
    })
}

/// 秒數：負的、NaN、無限大都當 0（後端資料壞了也不畫出 NaN 高度）
fn secs(s: f64) -> f64 {
    if s.is_finite() {
        s.max(0.0)
    } else {
        0.0
    }
}

fn text(s: String, x: f64, y: f64, color: u32, align: TextAlign) -> Prim {
    Prim::Text {
        text: s,
        x,
        y,
        font: make_font(SMALL_PX, "sans-serif", None),
        color: css(color),
        align,
        baseline: TextBaseline::Alphabetic,
    }
}

/// "YYYY-MM-DD"（後面多的忽略）→ 從 1970-01-01 起的天數（Howard Hinnant 的 days_from_civil）
pub fn day_number(s: &str) -> Option<i64> {
    let mut it = s.get(..10)?.split('-');
    let mut num = || it.next()?.parse::<i64>().ok();
    let (y, m, d) = (num()?, num()?, num()?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y0 = if m <= 2 { y - 1 } else { y };
    let era = y0.div_euclid(400);
    let yoe = y0 - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let z = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    // 02-31 這種不存在的日子會滾到下個月：換回來對不上就不收
    (civil(z) == (y, m, d)).then_some(z)
}

/// day_number 的反向：(年, 月, 日)
fn civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// day_number 的反向："YYYY-MM-DD"
pub fn date_str(z: i64) -> String {
    let (y, m, d) = civil(z);
    format!("{y:04}-{m:02}-{d:02}")
}

/// 年曆四級的深淺（強調色占多少）
const LEVELS: [f64; 4] = [0.45, 0.63, 0.81, 1.0];

/// 0 = 星期日
fn weekday(z: i64) -> i64 {
    (z + 4).rem_euclid(7)
}

/// 每天分鐘長條：一天一根，最多的那天撐滿；底下標頭、中、尾三個日期，左上標最多幾分鐘
pub struct DailyBars {
    /// 照日期排好（後端給的順序）
    pub days: Vec<(String, f64)>,
}

impl DailyBars {
    pub fn prims(&self, w: f64, h: f64, c: &Colors, selected: Option<&str>) -> Vec<Prim> {
        self.prims_since(w, h, c, selected, None)
    }

    /// 用年曆同一個起日標出還沒有紀錄的區間。較早的正值照樣畫。
    pub fn prims_since(
        &self,
        w: f64,
        h: f64,
        c: &Colors,
        selected: Option<&str>,
        since: Option<&str>,
    ) -> Vec<Prim> {
        let n = self.days.len();
        if n == 0 {
            return vec![];
        }
        let slot = w / n as f64;
        let base = h - AXIS_H;
        let max = self.days.iter().map(|d| secs(d.1)).fold(0.0, f64::max);
        let mut out = vec![];
        if let Some(since) = since.and_then(day_number).filter(|_| base > TOP_H) {
            let unrecorded = self
                .days
                .iter()
                .map(|(day, sec)| secs(*sec) == 0.0 && day_number(day).is_some_and(|d| d < since));
            let mut start = None;
            for (i, missing) in unrecorded.chain([false]).enumerate() {
                if missing {
                    start.get_or_insert(i);
                } else if let Some(from) = start.take() {
                    let x = from as f64 * slot;
                    let width = (i - from) as f64 * slot;
                    out.push(Prim::Rect {
                        x,
                        y: TOP_H,
                        w: width,
                        h: base - TOP_H,
                        color: css(mix(c.bg, c.line, 0.4)),
                    });
                    if width >= 64.0 && base - TOP_H >= 20.0 {
                        out.push(text(
                            "沒有紀錄".into(),
                            x + width / 2.0,
                            (base + TOP_H + SMALL_PX) / 2.0,
                            c.muted,
                            TextAlign::Center,
                        ));
                    }
                }
            }
        }
        for (i, (day, sec)) in self.days.iter().enumerate() {
            // 有讀的天至少 8% 高（同網頁 WikiReading），讀一兩分鐘的那天才看得出來
            let bh = if max > 0.0 && secs(*sec) > 0.0 {
                (secs(*sec) / max).max(0.08) * (base - TOP_H)
            } else {
                0.0
            };
            if bh <= 0.0 {
                continue;
            }
            let on = Some(day.as_str()) == selected;
            out.push(Prim::Rect {
                x: i as f64 * slot + slot * 0.15,
                y: base - bh,
                w: (slot * 0.7).max(1.0),
                h: bh,
                color: css(if on { c.fg } else { c.accent }),
            });
        }
        out.push(Prim::Rect {
            x: 0.0,
            y: base,
            w,
            h: 1.0,
            color: css(c.line),
        });
        let mut marks = vec![
            (0, TextAlign::Left),
            (n / 2, TextAlign::Center),
            (n - 1, TextAlign::Right),
        ];
        marks.dedup_by_key(|m| m.0);
        for (i, align) in marks {
            let Some((_, m, d)) = day_number(&self.days[i].0).map(civil) else {
                continue;
            };
            let x = match align {
                TextAlign::Left => 0.0,
                TextAlign::Right => w,
                _ => (i as f64 + 0.5) * slot,
            };
            out.push(text(format!("{m}/{d}"), x, h - 3.0, c.muted, align));
        }
        if max > 0.0 {
            let mins = (max / 60.0).round();
            out.push(text(
                format!("最多 {mins} 分"),
                0.0,
                TOP_H - 4.0,
                c.muted,
                TextAlign::Left,
            ));
        }
        out
    }

    /// (x, y) 點到哪一天（BarTap）；整欄都算，不用點中長條
    pub fn hit(&self, w: f64, h: f64, x: f64, y: f64) -> Option<&str> {
        if self.days.is_empty() || !(0.0..w).contains(&x) || !(0.0..=h).contains(&y) {
            return None;
        }
        let i = (x / (w / self.days.len() as f64)) as usize;
        self.days.get(i).map(|d| d.0.as_str())
    }
}

/// 一年閱讀日曆（像 GitHub 的貢獻圖）：一欄一週（星期日在上）、最右一欄是今天那週；
/// 格子大小照高度，欄數照寬度（最多 53 週）。沒讀是 line 色，有讀分四級從底色往 accent 走
pub struct CalendarHeat {
    pub days: Vec<(String, f64)>,
    /// 今天（YYYY-MM-DD）；最右一欄到這天為止
    pub today: String,
    /// 開始記錄的那天：更早又沒數字的格子畫淡，跟「那天沒有」分得出來
    pub since: Option<String>,
}

struct Grid {
    pitch: f64,
    cols: i64,
    /// 第一欄星期日那天、今天
    start: i64,
    today: i64,
}

impl CalendarHeat {
    fn grid(&self, w: f64, h: f64) -> Option<Grid> {
        let today = day_number(&self.today)?;
        let pitch = (h - MONTH_H) / 7.0;
        if !(pitch > 0.0 && w > 0.0) {
            return None;
        }
        let cols = ((w / pitch).floor() as i64).clamp(1, 53);
        Some(Grid {
            pitch,
            cols,
            start: today - weekday(today) - 7 * (cols - 1),
            today,
        })
    }

    pub fn prims(&self, w: f64, h: f64, c: &Colors, selected: Option<&str>) -> Vec<Prim> {
        let Some(g) = self.grid(w, h) else {
            return vec![];
        };
        let mut sum: HashMap<i64, f64> = HashMap::new();
        for (d, s) in &self.days {
            if let Some(z) = day_number(d) {
                *sum.entry(z).or_default() += secs(*s);
            }
        }
        let max = sum.values().copied().fold(0.0, f64::max);
        let selected = selected.and_then(day_number);
        let since = self.since.as_deref().and_then(day_number);
        // 沒聽的日子墊淡一點，最淺的一級深一點，兩個才分得出來（深淺主題都是）
        let unrecorded = mix(c.bg, c.line, 0.25);
        let none = mix(c.bg, c.line, 0.75);
        let cell = g.pitch * 0.8;
        let mut out = vec![];
        for col in 0..g.cols {
            let sunday = g.start + col * 7;
            let (_, m, d) = civil(sunday);
            // 這個月第一個星期日那欄標月份（跟 GitHub 一樣）；最右欄不標，免得字超出去
            if col < g.cols - 1 && d <= 7 {
                out.push(text(
                    format!("{m}月"),
                    col as f64 * g.pitch,
                    MONTH_H - 4.0,
                    c.muted,
                    TextAlign::Left,
                ));
            }
            for row in 0..7 {
                let z = sunday + row;
                if z > g.today {
                    break;
                }
                let v = sum.get(&z).copied().unwrap_or(0.0);
                let color = if v > 0.0 && max > 0.0 {
                    let level = ((v / max) * 4.0).ceil().clamp(1.0, 4.0) as usize;
                    mix(c.bg, c.accent, LEVELS[level - 1])
                } else if since.is_some_and(|s| z < s) {
                    unrecorded
                } else {
                    none
                };
                let (x, y) = (col as f64 * g.pitch, MONTH_H + row as f64 * g.pitch);
                out.push(Prim::Rect {
                    x,
                    y,
                    w: cell,
                    h: cell,
                    color: css(color),
                });
                if Some(z) == selected {
                    let (x1, y1) = (x + cell, y + cell);
                    out.push(Prim::Stroke {
                        path: vec![
                            PathOp::MoveTo(x, y),
                            PathOp::LineTo(x1, y),
                            PathOp::LineTo(x1, y1),
                            PathOp::LineTo(x, y1),
                            PathOp::Close,
                        ],
                        color: css(c.fg),
                        width: 1.5,
                        dash: vec![],
                        cap: LineCap::Butt,
                    });
                }
            }
        }
        // 哪一列是星期幾。標在右邊：兩個 App 的年曆一開都捲到最右；右邊放不下就不標
        // 靠右緣放；標二四六不標一三五：「一」挨著格子看起來像伸出一條線
        let x = w - SMALL_PX;
        if x - ((g.cols - 1) as f64 * g.pitch + cell) >= 2.0 {
            for (row, day) in [(2, "二"), (4, "四"), (6, "六")] {
                let y = MONTH_H + f64::from(row) * g.pitch + cell / 2.0 + SMALL_PX * 0.35;
                out.push(text(day.into(), x, y, c.muted, TextAlign::Left));
            }
        }
        out
    }

    /// (x, y) 點到哪一天（DayTap）；今天以後、格子外回 None
    pub fn hit(&self, w: f64, h: f64, x: f64, y: f64) -> Option<String> {
        if !(x.is_finite() && y.is_finite()) {
            return None;
        }
        let g = self.grid(w, h)?;
        let (col, row) = (
            (x / g.pitch).floor() as i64,
            ((y - MONTH_H) / g.pitch).floor() as i64,
        );
        if !(0..g.cols).contains(&col) || !(0..7).contains(&row) {
            return None;
        }
        let z = g.start + col * 7 + row;
        (z <= g.today).then(|| date_str(z))
    }
}

/// 時間花在哪些書／領域：矩形樹圖，面積＝秒數。資料照後端 /wiki/history?by=book|domain 的 totals。
/// 版面、字、放不下少寫、點哪塊都是 qt-chart 的 Treemap（App 樣式）；這裡只定顏色（越久越接近 accent，選中 fg）和第二行字
pub struct ShareMap {
    /// (key, title, 秒)
    pub items: Vec<(String, String, f64)>,
}

impl ShareMap {
    /// 0 秒、壞值的塊 qt-chart 排成零面積，不畫也點不到；Treemap 的索引就是 `items` 的索引
    fn treemap(&self, w: f64, h: f64, color: impl Fn(&str, f64) -> String) -> Treemap {
        let items = self
            .items
            .iter()
            .map(|(key, title, s)| TreemapItem {
                label: title.clone(),
                value: secs(*s),
                color: color(key, secs(*s)),
                text: duration(secs(*s)),
            })
            .collect();
        Treemap {
            width: w,
            height: h,
            items,
            style: TreemapStyle::App,
            legend: None,
            other: None,
        }
    }

    pub fn prims(
        &self,
        w: f64,
        h: f64,
        c: &Colors,
        m: &dyn TextMeasurer,
        selected: Option<&str>,
    ) -> Vec<Prim> {
        let max = self.items.iter().map(|it| secs(it.2)).fold(0.0, f64::max);
        self.treemap(w, h, |key, s| {
            css(if Some(key) == selected {
                c.fg
            } else if max > 0.0 {
                mix(c.bg, c.accent, 0.35 + 0.65 * s / max)
            } else {
                c.bg
            })
        })
        .render(m)
    }

    /// (x, y) 點到哪一塊的 key（ItemTap）；塊之間的縫不算
    pub fn hit(&self, w: f64, h: f64, x: f64, y: f64) -> Option<&str> {
        let i = self.treemap(w, h, |_, _| String::new()).hit(x, y)?;
        Some(self.items[i].0.as_str())
    }
}

/// 第二行字：「2 小時 5 分」「45 分」「不到 1 分」
fn duration(s: f64) -> String {
    let m = (s / 60.0).round() as i64;
    match (m / 60, m % 60) {
        (0, 0) => "不到 1 分".into(),
        (0, m) => format!("{m} 分"),
        (h, 0) => format!("{h} 小時"),
        (h, m) => format!("{h} 小時 {m} 分"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const C: Colors = Colors {
        bg: 0xffffff,
        fg: 0x111111,
        muted: 0x777777,
        line: 0xdddddd,
        accent: 0x884400,
    };

    // mutation：閏年、月份換算錯 → 紅
    #[test]
    fn dates_round_trip() {
        assert_eq!(day_number("1970-01-01"), Some(0));
        assert_eq!(day_number("2000-03-01"), Some(11_017));
        assert_eq!(day_number("2026-12-15T08:00"), day_number("2026-12-15"));
        assert_eq!(weekday(day_number("2026-12-15").unwrap()), 2, "星期二");
        for z in [-1000, 0, 11_016, 11_017, 20_802] {
            assert_eq!(day_number(&date_str(z)), Some(z));
        }
        assert_eq!(
            date_str(day_number("2024-02-29").unwrap() + 1),
            "2024-03-01"
        );
        for bad in [
            "",
            "2026-13-01",
            "2026-1-1",
            "abcd-ef-gh",
            "2026-02-31",
            "2025-02-29",
        ] {
            assert_eq!(day_number(bad), None, "{bad}");
        }
    }

    // mutation：不標、標錯列、超出右邊、放不下還硬標 → 紅
    #[test]
    fn calendar_weekdays() {
        let cal = CalendarHeat {
            days: vec![],
            today: "2026-12-15".into(),
            since: None,
        };
        let labels = |w: f64, h: f64| -> Vec<(String, f64, f64)> {
            cal.prims(w, h, &C, None)
                .iter()
                .filter_map(|p| match p {
                    Prim::Text { text, x, y, .. } if !text.ends_with('月') => {
                        Some((text.clone(), *x, *y))
                    }
                    _ => None,
                })
                .collect()
        };
        // 手機的尺寸
        let l = labels(1070.0, 154.0);
        let names: Vec<&str> = l.iter().map(|l| l.0.as_str()).collect();
        assert_eq!(names, ["二", "四", "六"]);
        let pitch = (154.0 - MONTH_H) / 7.0;
        for (i, (_, x, y)) in l.iter().enumerate() {
            let top = MONTH_H + (2 * i + 2) as f64 * pitch;
            assert!(*x >= 52.0 * pitch + pitch * 0.8 + 4.0 && x + SMALL_PX <= 1070.0);
            assert!(*y > top && *y <= top + pitch, "{y}");
        }
        assert!(labels(53.0 * pitch, 154.0).is_empty());
        // 電腦版最窄：一週 16、寬 53.6 週
        assert_eq!(labels(53.6 * 16.0, 7.0 * 16.0 + MONTH_H).len(), 3);
    }

    fn rects(ps: &[Prim]) -> Vec<(f64, f64, f64, f64, &str)> {
        ps.iter()
            .filter_map(|p| match p {
                Prim::Rect { x, y, w, h, color } => Some((*x, *y, *w, *h, color.as_str())),
                _ => None,
            })
            .collect()
    }

    // mutation：不照最大值撐滿、0 的也畫、選中的沒換色、點到隔壁 → 紅
    #[test]
    fn daily_bars() {
        let b = DailyBars {
            days: vec![
                ("2026-12-13".into(), 600.0),
                ("2026-12-14".into(), 0.0),
                ("2026-12-15".into(), 1200.0),
            ],
        };
        let (w, h) = (300.0, 120.0);
        let ps = b.prims(w, h, &C, Some("2026-12-15"));
        let r = rects(&ps);
        // 兩根長條＋底線；最多的撐滿 base−TOP_H，一半的一半高
        assert_eq!(r.len(), 3);
        let full = h - AXIS_H - TOP_H;
        assert_eq!((r[0].3, r[0].4), (full / 2.0, "#884400"));
        assert_eq!((r[1].3, r[1].4), (full, "#111111"));
        assert!(ps
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text == "最多 20 分")));
        assert!(ps
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text == "12/15")));
        assert_eq!(b.hit(w, h, 10.0, 50.0), Some("2026-12-13"));
        assert_eq!(b.hit(w, h, 299.0, 50.0), Some("2026-12-15"));
        assert_eq!(b.hit(w, h, 300.0, 50.0), None);
        assert!(DailyBars { days: vec![] }.prims(w, h, &C, None).is_empty());
        assert_eq!(b.hit(w, h, f64::NAN, 50.0), None);
        // 壞掉的秒數當 0：不畫、也不讓別根變 NaN
        let bad = DailyBars {
            days: vec![
                ("2026-12-14".into(), f64::INFINITY),
                ("2026-12-15".into(), f64::NAN),
                ("2026-12-16".into(), 60.0),
            ],
        };
        let ps = bad.prims(w, h, &C, None);
        let r = rects(&ps);
        assert_eq!(r.len(), 2, "只有 60 秒那根＋底線");
        assert!(r.iter().all(|x| x.1.is_finite() && x.3.is_finite()));
        // 讀很少的那天至少 8% 高（同網頁），不會看起來像沒讀
        let tiny = DailyBars {
            days: vec![("2026-12-15".into(), 3600.0), ("2026-12-16".into(), 30.0)],
        };
        let ps = tiny.prims(w, h, &C, None);
        let r = rects(&ps);
        assert!((r[1].3 - full * 0.08).abs() < 1e-9, "{}", r[1].3);
    }

    #[test]
    fn daily_bars_marks_unrecorded_days_without_covering_existing_data() {
        let bars = DailyBars {
            days: vec![
                ("2026-12-11".into(), 60.0),
                ("2026-12-12".into(), 0.0),
                ("2026-12-13".into(), 0.0),
                ("2026-12-14".into(), 0.0),
                ("2026-12-15".into(), 0.0),
                ("2026-12-16".into(), 120.0),
            ],
        };
        for w in [330.0, 800.0] {
            let h = 120.0;
            let plot = bars.prims_since(w, h, &C, None, Some("2026-12-15"));
            let plain = bars.prims(w, h, &C, None);
            let slot = w / 6.0;
            let rects = rects(&plot);
            let (x, y, width, height, _) = rects[0];
            assert_eq!(
                (x, y, width, height),
                (slot, TOP_H, slot * 3.0, h - AXIS_H - TOP_H)
            );
            assert!(matches!(&plot[1], Prim::Text { text, .. } if text == "沒有紀錄"));
            assert_eq!(format!("{:?}", &plot[2..]), format!("{plain:?}"));
            assert_eq!(bars.hit(w, h, slot * 2.5, 60.0), Some("2026-12-13"));
        }
    }

    // mutation：今天不在最右欄、畫到今天以後、最多的那天不是 accent、點到的日期錯 → 紅
    #[test]
    fn calendar_heat() {
        let cal = CalendarHeat {
            days: vec![
                ("2026-12-15".into(), 3600.0),
                ("2026-12-01".into(), 600.0),
                ("2026-12-01".into(), 300.0),
            ],
            today: "2026-12-15".into(),
            since: None,
        };
        let (w, h) = (720.0, 120.0);
        let ps = cal.prims(w, h, &C, Some("2026-12-01"));
        let pitch = (h - MONTH_H) / 7.0;
        let cols = (w / pitch).floor();
        let r = rects(&ps);
        // 最後一格是今天（星期二，最右欄第 3 列），最多 → accent 本色
        let last = r.last().unwrap();
        assert_eq!(
            (last.0, last.1),
            ((cols - 1.0) * pitch, MONTH_H + 2.0 * pitch)
        );
        assert_eq!(last.4, "#884400");
        assert_eq!(r.len() as f64, (cols - 1.0) * 7.0 + 3.0);
        // 12/1 合計 900 秒（1/4 最多）→ 第 1 級；選中的有外框
        let first_level = format!("#{:06x}", mix(C.bg, C.accent, LEVELS[0]));
        assert_eq!(r.iter().filter(|x| x.4 == first_level).count(), 1);
        assert_eq!(
            ps.iter()
                .filter(|p| matches!(p, Prim::Stroke { .. }))
                .count(),
            1
        );
        assert!(ps
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text == "12月")));
        let at = |row: f64| {
            cal.hit(
                w,
                h,
                (cols - 1.0) * pitch + 1.0,
                MONTH_H + row * pitch + 1.0,
            )
        };
        assert_eq!(at(2.0).as_deref(), Some("2026-12-15"));
        assert_eq!(at(0.0).as_deref(), Some("2026-12-13"));
        assert_eq!(at(3.0), None, "明天");
        assert_eq!(cal.hit(w, h, f64::NAN, 30.0), None);
        // 開始記錄前、沒數字的畫淡；之後沒數字的、之前有數字的照舊
        let cal = CalendarHeat {
            since: Some("2026-12-14".into()),
            ..cal
        };
        let ps = cal.prims(w, h, &C, None);
        let r = rects(&ps);
        let line = format!("#{:06x}", mix(C.bg, C.line, 0.75));
        let faint = format!("#{:06x}", mix(C.bg, C.line, 0.25));
        assert_ne!(faint, line);
        let n = |color: &str| r.iter().filter(|x| x.4 == color).count();
        assert_eq!(n(&line), 1, "只有 12/14");
        assert_eq!(n(&faint), r.len() - 3, "12/14、12/15、12/1 以外");
        assert!(CalendarHeat {
            days: vec![],
            today: "壞".into(),
            since: None,
        }
        .prims(w, h, &C, None)
        .is_empty());
    }

    // mutation：最淺那級太淡、沒聽的格太深（兩個分不出來）→ 紅
    #[test]
    fn 年曆沒聽和聽一點分得出來() {
        let bright = |c: u32| {
            let [_, r, g, b] = c.to_be_bytes().map(|v| (f64::from(v) / 255.0).powf(2.2));
            0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
        };
        // App 預設的淺色、深色：(底, 線, 強調)
        for (bg, line, accent) in [
            (0x00fb_faf7, 0x00e4_dfd4, 0x008a_5a2b),
            (0x001b_1a18, 0x0033_302b, 0x00d9_a066),
        ] {
            let (none, little) = (
                bright(mix(bg, line, 0.75)),
                bright(mix(bg, accent, LEVELS[0])),
            );
            let ratio = none.max(little) / none.min(little);
            assert!(ratio > 1.4, "{bg:06x} {ratio}");
        }
    }

    // mutation：壞值不當 0、顏色不照長短、選中不變色、hit 回錯 key → 紅
    #[test]
    fn share_map_colors_and_hit() {
        use qt_chart::render::text::FixedWidthMeasurer;
        let it = |k: &str, s: f64| (k.to_string(), format!("書{k}"), s);
        let sm = ShareMap {
            items: vec![
                it("c", 0.0),
                it("b", 1800.0),
                it("a", 3600.0),
                it("d", f64::NAN),
            ],
        };
        let (w, h) = (300.0, 200.0);
        let fills = |sel| -> Vec<String> {
            sm.prims(w, h, &C, &FixedWidthMeasurer, sel)
                .into_iter()
                .filter_map(|p| match p {
                    Prim::Fill { color, .. } => Some(color),
                    _ => None,
                })
                .collect()
        };
        // 大到小畫：a 是 accent，b 淡一點但不是底色
        let f = fills(None);
        assert_eq!(f.len(), 2, "0 秒、NaN 不畫");
        assert_eq!(f[0], css(C.accent));
        assert!(f[1] != f[0] && f[1] != css(C.bg));
        assert_eq!(fills(Some("b"))[1], css(C.fg));
        let tiles = sm.treemap(w, h, |_, _| String::new()).layout();
        let mid = |i: usize| {
            let t = &tiles[i];
            ((t.x0 + t.x1) / 2.0, (t.y0 + t.y1) / 2.0)
        };
        let (ax, ay) = mid(0);
        let (bx, by) = mid(1);
        assert_eq!(sm.hit(w, h, ax, ay), Some("a"));
        assert_eq!(sm.hit(w, h, bx, by), Some("b"));
        assert_eq!(sm.hit(w, h, f64::NAN, ay), None);
        let none = ShareMap {
            items: vec![it("x", 0.0)],
        };
        assert!(none.prims(w, h, &C, &FixedWidthMeasurer, None).is_empty());
        assert_eq!(none.hit(w, h, 10.0, 10.0), None);
    }

    #[test]
    fn duration_text() {
        assert_eq!(duration(20.0), "不到 1 分");
        assert_eq!(duration(45.0 * 60.0), "45 分");
        assert_eq!(duration(7200.0), "2 小時");
        assert_eq!(duration(7500.0), "2 小時 5 分");
    }
}
