//! 已實現損益頁的兩張圖，照網站 `pages/portfolio/pnl/`：
//! - `DistBars`：`DistributionBar.tsx`（`RBucketHistogram`、`ReturnBucketHistogram` 共用）：一列一格的橫向長條，
//!   名稱｜長條（最多的那格撐滿）｜筆數（佔比），賺的在上、虧的在下，中間一條 Break-even 虛線；點一列篩交易。
//! - `MonthCalendar`：`DailyPerformanceCalendar.tsx` 的一個月：週一到週五的格子，依當日已平倉損益上色（跟當月最大比
//!   分三級）、格內金額＋筆數，最右一欄是那一週合計。
//!
//! 網站都是 DOM，這裡照 Tailwind 的值換成座標（CSS 像素，原點在圖左上角），字放在那一行正中間。
//! 每格的名稱、順序、哪幾天有多少損益都由呼叫端給（網站前端自己從交易加總，App 拿後端算好的）。
//! shortcut: 沒有 hover 變亮、月份前後鍵、「隱藏金額」開關本身，App 自己畫；`hide` 只管金額要不要印
use crate::helpers::color::{page, readable};
use crate::helpers::js::number_to_string;
use crate::render::text::{make_font, measure_text, TextMeasurer};
use crate::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};

const SANS: &str = "\"Inter Variable\", system-ui, sans-serif";
const MONO: &str = "\"JetBrains Mono Variable\", \"Roboto Mono Variable\", monospace";
const RADIUS: f64 = 4.0;

/// 網站 index.css 的 :root（淺色）和 .dark
struct Theme {
    up: (u8, u8, u8),
    down: (u8, u8, u8),
    foreground: (u8, u8, u8),
    muted: (u8, u8, u8),
    surface2: (u8, u8, u8),
    border: &'static str,
    accent: &'static str,
}

fn theme(dark: bool) -> Theme {
    if dark {
        Theme {
            up: (239, 83, 80),
            down: (38, 166, 154),
            foreground: (250, 250, 250),
            muted: (135, 135, 135),
            surface2: (20, 20, 22),
            border: "rgb(51, 51, 51)",
            accent: "#2dd4bf",
        }
    } else {
        Theme {
            up: (220, 38, 38),
            down: (22, 163, 74),
            foreground: (9, 9, 11),
            muted: (113, 113, 122),
            surface2: (247, 247, 248),
            border: "rgb(228, 228, 231)",
            accent: "#0d9488",
        }
    }
}

fn rgba(c: (u8, u8, u8), a: f64) -> String {
    if a >= 1.0 {
        format!("rgb({}, {}, {})", c.0, c.1, c.2)
    } else {
        format!("rgba({}, {}, {}, {})", c.0, c.1, c.2, number_to_string(a))
    }
}

fn text(s: String, x: f64, y: f64, font: String, color: String, align: TextAlign) -> Prim {
    Prim::Text {
        text: s,
        x,
        y,
        font,
        color,
        align,
        baseline: TextBaseline::Middle,
    }
}

fn round_rect(x: f64, y: f64, w: f64, h: f64, color: String) -> Prim {
    Prim::Fill {
        path: vec![PathOp::RoundRect(x, y, w, h, [RADIUS; 4])],
        color,
    }
}

/// `Math.round(n).toLocaleString()`，`sign` 時正的（含 0）前面加 +
fn grouped(n: f64, sign: bool) -> String {
    let r = (n + 0.5).floor();
    let digits = format!("{}", r.abs() as u64);
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    match (r < 0.0, sign) {
        (true, _) => format!("-{out}"),
        (false, true) => format!("+{out}"),
        (false, false) => out,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DistRow {
    pub label: String,
    pub count: u32,
    /// 後端給的佔比，已經是 0–100
    pub pct: f64,
    /// 長條顏色：正的用漲色、負的用跌色，絕對值是濃度。網站 R 倍數由上到下是
    /// 1、0.8、0.6、0.45、0.3｜-0.4、-0.7、-1；報酬 % 是 1、0.8、0.6、0.45、0.3｜-0.3、-0.45、-0.6、-0.8、-1
    pub tone: f64,
}

#[derive(Clone)]
pub struct DistBars {
    pub width: f64,
    pub rows: Vec<DistRow>,
    /// 前幾列是賺的；Break-even 線畫在這幾列後面。None 不畫
    pub gains: Option<usize>,
    /// 選中的那列（底色＋一圈 accent）
    pub selected: Option<usize>,
    pub dark: bool,
}

impl DistBars {
    /// py-1＋長條 h-5＋py-1
    const ROW: f64 = 28.0;
    /// space-y-0.5
    const GAP: f64 = 2.0;
    const BAR: f64 = 20.0;
    /// px-1、名稱 w-32、gap-2、筆數 w-20
    const PAD: f64 = 4.0;
    const LABEL: f64 = 128.0;
    const COL_GAP: f64 = 8.0;
    const COUNT: f64 = 80.0;
    /// Break-even：py-1.5＋10px 字一行 15
    const DIVIDER: f64 = 27.0;

    fn divider_at(&self) -> Option<usize> {
        self.gains.filter(|&g| g > 0 && g < self.rows.len())
    }

    /// 第 `i` 列的上緣
    fn row_y(&self, i: usize) -> f64 {
        let div = self.divider_at().filter(|&g| i >= g);
        i as f64 * (Self::ROW + Self::GAP) + div.map_or(0.0, |_| Self::DIVIDER + Self::GAP)
    }

    pub fn height(&self) -> f64 {
        match self.rows.len() {
            0 => 0.0,
            n => self.row_y(n - 1) + Self::ROW,
        }
    }

    /// 點到哪一列；0 筆的那列點不到（網站 disabled）
    pub fn hit(&self, x: f64, y: f64) -> Option<usize> {
        if x < 0.0 || x >= self.width {
            return None;
        }
        (0..self.rows.len()).find(|&i| {
            let top = self.row_y(i);
            y >= top && y < top + Self::ROW && self.rows[i].count > 0
        })
    }

    pub fn render(&self, m: &dyn TextMeasurer) -> Vec<Prim> {
        let t = theme(self.dark);
        let max = self.rows.iter().map(|r| r.count).max().unwrap_or(0).max(1) as f64;
        let bar_x = Self::PAD + Self::LABEL + Self::COL_GAP;
        let bar_w = (self.width - bar_x - Self::COL_GAP - Self::COUNT - Self::PAD).max(0.0);
        let sans = make_font(12.0, SANS, None);
        let mono = make_font(12.0, MONO, None);
        let mono_bold = make_font(12.0, MONO, Some("600"));
        let mut out = Vec::new();
        for (i, r) in self.rows.iter().enumerate() {
            let top = self.row_y(i);
            let mid = top + Self::ROW / 2.0;
            // 0 筆：整列 opacity-50
            let fade = if r.count > 0 { 1.0 } else { 0.5 };
            if self.selected == Some(i) {
                out.push(round_rect(
                    0.0,
                    top,
                    self.width,
                    Self::ROW,
                    rgba(t.surface2, 1.0),
                ));
                out.push(Prim::Stroke {
                    path: vec![PathOp::RoundRect(
                        0.5,
                        top + 0.5,
                        self.width - 1.0,
                        Self::ROW - 1.0,
                        [RADIUS; 4],
                    )],
                    color: t.accent.into(),
                    width: 1.0,
                    dash: vec![],
                    cap: LineCap::Butt,
                });
            }
            out.push(text(
                r.label.clone(),
                Self::PAD,
                mid,
                sans.clone(),
                rgba(t.muted, fade),
                TextAlign::Left,
            ));
            let bar_y = top + (Self::ROW - Self::BAR) / 2.0;
            out.push(round_rect(
                bar_x,
                bar_y,
                bar_w,
                Self::BAR,
                rgba(t.surface2, 0.5 * fade),
            ));
            if r.count > 0 {
                let base = if r.tone >= 0.0 { t.up } else { t.down };
                out.push(round_rect(
                    bar_x,
                    bar_y,
                    bar_w * r.count as f64 / max,
                    Self::BAR,
                    rgba(base, r.tone.abs().min(1.0)),
                ));
            }
            // 「筆數 (佔比%)」靠右：先放佔比，筆數接在它左邊隔 ml-1
            let right = self.width - Self::PAD;
            let pct = format!("({}%)", crate::helpers::js::to_fixed(r.pct, 1));
            let pct_w = measure_text(m, &pct, &mono);
            out.push(text(
                r.count.to_string(),
                right - pct_w - 4.0,
                mid,
                mono_bold.clone(),
                rgba(t.foreground, fade),
                TextAlign::Right,
            ));
            out.push(text(
                pct,
                right,
                mid,
                mono.clone(),
                rgba(t.muted, fade),
                TextAlign::Right,
            ));
        }
        if let Some(g) = self.divider_at() {
            let mid = self.row_y(g) - Self::GAP - Self::DIVIDER / 2.0;
            let font = make_font(11.0, SANS, None);
            let label = "Break-even";
            // 字左右各 px-2
            let half = measure_text(m, label, &font) / 2.0 + 8.0;
            let c = self.width / 2.0;
            for (from, to) in [(0.0, c - half), (c + half, self.width)] {
                out.push(Prim::Stroke {
                    path: vec![PathOp::MoveTo(from, mid), PathOp::LineTo(to, mid)],
                    color: t.border.into(),
                    width: 1.0,
                    dash: vec![3.0, 3.0],
                    cap: LineCap::Butt,
                });
            }
            out.push(text(
                label.into(),
                c,
                mid,
                font,
                rgba(t.muted, 1.0),
                TextAlign::Center,
            ));
        }
        out
    }
}

/// 一個交易日
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalendarDay {
    /// 幾號（1–31）
    pub day: u32,
    /// 當日已平倉淨損益
    pub net: f64,
    /// 當日平倉筆數；後端沒給就填 0，那一行不畫、金額放格子正中間
    pub count: u32,
}

#[derive(Clone)]
pub struct MonthCalendar {
    pub width: f64,
    pub year: i32,
    /// 1–12
    pub month: u32,
    /// 有平倉的日子；週末的會被略過
    pub days: Vec<CalendarDay>,
    /// 當月平倉部位投入的本金；有就多一行「投入｜平倉報酬」
    pub invested: Option<f64>,
    /// 隱藏金額（顏色和筆數留著）
    pub hide: bool,
    pub dark: bool,
}

/// 一格的位置；`index` 是 `days` 的索引
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalendarCell {
    pub index: usize,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// 從 1970-01-01 起算的天數（Howard Hinnant 的 days_from_civil）
fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

impl MonthCalendar {
    /// 月份那行 text-xs
    const TITLE: f64 = 16.0;
    /// 投入那行 text-[10px]
    const SUB: f64 = 15.0;
    /// 表頭：10px 字＋py-0.5
    const HEAD: f64 = 19.0;
    /// 格子 h-8＋td p-0.5
    const CELL: f64 = 32.0;
    const PADDING: f64 = 2.0;

    /// 這個月的每個週一到週五：(第幾列, 第幾欄 0＝週一, 幾號)
    fn weekdays(&self) -> Vec<(usize, usize, u32)> {
        let first = days_from_civil(self.year, self.month, 1);
        let next = if self.month == 12 {
            days_from_civil(self.year + 1, 1, 1)
        } else {
            days_from_civil(self.year, self.month + 1, 1)
        };
        // 1970-01-01 是週四；換成 週一＝0
        let monday = |n: i64| n - (n + 3).rem_euclid(7);
        let mut rows: Vec<i64> = Vec::new();
        let mut out = Vec::new();
        for n in first..next {
            let col = (n + 3).rem_euclid(7) as usize;
            if col > 4 {
                continue;
            }
            if rows.last() != Some(&monday(n)) {
                rows.push(monday(n));
            }
            out.push((rows.len() - 1, col, (n - first) as u32 + 1));
        }
        out
    }

    fn table_top(&self) -> f64 {
        if self.invested.is_some_and(|v| v > 0.0) {
            Self::TITLE + 2.0 + Self::SUB + 6.0
        } else {
            Self::TITLE + 6.0
        }
    }

    fn row_h() -> f64 {
        Self::CELL + Self::PADDING * 2.0
    }

    pub fn height(&self) -> f64 {
        let rows = self.weekdays().last().map_or(0, |w| w.0 + 1);
        self.table_top() + Self::HEAD + rows as f64 * Self::row_h()
    }

    /// 有資料的格子
    pub fn cells(&self) -> Vec<CalendarCell> {
        let col_w = self.width / 6.0;
        let top = self.table_top() + Self::HEAD;
        let grid = self.weekdays();
        self.days
            .iter()
            .enumerate()
            .filter_map(|(index, d)| {
                let (row, col, _) = grid.iter().find(|g| g.2 == d.day)?;
                Some(CalendarCell {
                    index,
                    x: *col as f64 * col_w + Self::PADDING,
                    y: top + *row as f64 * Self::row_h() + Self::PADDING,
                    w: col_w - Self::PADDING * 2.0,
                    h: Self::CELL,
                })
            })
            .collect()
    }

    /// 點到哪一天（`days` 的索引）
    pub fn hit(&self, x: f64, y: f64) -> Option<usize> {
        self.cells()
            .into_iter()
            .find(|c| x >= c.x && x < c.x + c.w && y >= c.y && y < c.y + c.h)
            .map(|c| c.index)
    }

    pub fn render(&self) -> Vec<Prim> {
        let t = theme(self.dark);
        let tone = |v: f64| if v >= 0.0 { t.up } else { t.down };
        let cells = self.cells();
        let nets = || cells.iter().map(|c| self.days[c.index].net);
        let month_net: f64 = nets().sum();
        let max_abs = nets().map(f64::abs).fold(0.0, f64::max);
        let mut out = vec![
            text(
                format!("{} 年 {} 月", self.year, self.month),
                0.0,
                Self::TITLE / 2.0,
                make_font(12.0, SANS, None),
                rgba(t.muted, 1.0),
                TextAlign::Left,
            ),
            text(
                if self.hide {
                    "••••".into()
                } else {
                    grouped(month_net, true)
                },
                self.width,
                Self::TITLE / 2.0,
                make_font(12.0, MONO, Some("600")),
                rgba(tone(month_net), 1.0),
                TextAlign::Right,
            ),
        ];
        let small = make_font(11.0, SANS, None);
        let small_mono = make_font(11.0, MONO, None);
        if let Some(inv) = self.invested.filter(|v| *v > 0.0) {
            let y = Self::TITLE + 2.0 + Self::SUB / 2.0;
            let amount = if self.hide {
                "••••".into()
            } else {
                grouped(inv, false)
            };
            out.push(text(
                format!("投入 {amount}"),
                0.0,
                y,
                small.clone(),
                rgba(t.muted, 1.0),
                TextAlign::Left,
            ));
            let pct = month_net / inv * 100.0;
            let sign = if pct >= 0.0 { "+" } else { "" };
            out.push(text(
                format!("平倉報酬 {sign}{}%", crate::helpers::js::to_fixed(pct, 2)),
                self.width,
                y,
                small.clone(),
                rgba(tone(pct), 1.0),
                TextAlign::Right,
            ));
        }
        let col_w = self.width / 6.0;
        let head_y = self.table_top() + Self::HEAD / 2.0;
        for (i, d) in ["一", "二", "三", "四", "五"].iter().enumerate() {
            out.push(text(
                (*d).into(),
                (i as f64 + 0.5) * col_w,
                head_y,
                small.clone(),
                rgba(t.muted, 0.6),
                TextAlign::Center,
            ));
        }
        out.push(text(
            "週".into(),
            self.width - Self::PADDING,
            head_y,
            small,
            rgba(t.muted, 0.6),
            TextAlign::Right,
        ));
        let mut weeks: Vec<(f64, f64)> = Vec::new(); // (列的 y, 週合計)
        for c in &cells {
            let d = self.days[c.index];
            match weeks.last_mut() {
                Some(w) if w.0 == c.y => w.1 += d.net,
                _ => weeks.push((c.y, d.net)),
            }
            // 0 沒有底色；其他跟當月最大比：>66% 最深、>33% 中、其餘淺
            let level = if d.net == 0.0 || max_abs == 0.0 {
                0.0
            } else {
                match d.net.abs() / max_abs {
                    r if r > 0.66 => 0.5,
                    r if r > 0.33 => 0.3,
                    _ => 0.15,
                }
            };
            let fill = (level > 0.0).then(|| rgba(tone(d.net), level));
            if let Some(f) = &fill {
                out.push(round_rect(c.x, c.y, c.w, c.h, f.clone()));
            }
            // 紅底紅字、綠底綠字看不清：有底色的格子字一律用主題前景色（深色白、淺色黑），
            // 使用者自訂的底色讓它對比不到 4.5 時 readable 換另一個。素底照原色
            let ink = |a: f64| match &fill {
                Some(f) => {
                    let fg = if self.dark { "#ffffff" } else { "#000000" };
                    readable(fg, f, page(self.dark))
                }
                None => rgba(tone(d.net), a),
            };
            let cx = c.x + c.w / 2.0;
            // 兩行都是 11px（不小於 11px）；只有一行時放格子正中間
            let amount_y = if d.count > 0 {
                c.y + 11.0
            } else {
                c.y + c.h / 2.0
            };
            if !self.hide {
                // Math.round(net / 100) / 10 + 'k'
                let k = (d.net / 100.0 + 0.5).floor() / 10.0;
                out.push(text(
                    format!("{}k", number_to_string(k)),
                    cx,
                    amount_y,
                    small_mono.clone(),
                    ink(1.0),
                    TextAlign::Center,
                ));
            }
            if d.count > 0 {
                out.push(text(
                    format!("{} 筆", d.count),
                    cx,
                    if self.hide {
                        c.y + c.h / 2.0
                    } else {
                        c.y + 22.0
                    },
                    small_mono.clone(),
                    ink(0.6),
                    TextAlign::Center,
                ));
            }
        }
        for (y, net) in weeks {
            let s = if self.hide {
                "••".to_string()
            } else if net == 0.0 {
                continue;
            } else {
                grouped(net, true)
            };
            out.push(text(
                s,
                self.width - Self::PADDING,
                y + Self::CELL / 2.0,
                small_mono.clone(),
                rgba(tone(net), 1.0),
                TextAlign::Right,
            ));
        }
        out
    }
}

/// Profit Trifecta 三角（網站 `pages/portfolio/pnl/ProfitTrifecta.tsx` 的 SVG，viewBox 200×180）：大三角切成四塊，
/// 上＝一致性（accent）、左下＝勝率（漲色）、右下＝盈虧比（warning），中間倒三角放總分。三個分數各 0–6，由後端／呼叫端算好。
/// 每塊的濃度 = 0.2 + 0.8 × 分數/6。
/// 跟網站不同的兩處：分數 ≥ 4 時底色很濃，字改用背景色（網站字和底同色，滿分時看不到）；「/ 18」網站是 7px，這裡不小於 11px。
pub struct Trifecta {
    /// 畫多寬；高是寬的 0.9
    pub width: f64,
    pub consistency: u32,
    pub win: u32,
    pub pl: u32,
    pub dark: bool,
}

impl Trifecta {
    pub fn height(&self) -> f64 {
        self.width * 0.9
    }

    pub fn render(&self) -> Vec<Prim> {
        let t = theme(self.dark);
        let k = self.width / 200.0;
        let (accent, warning, back) = if self.dark {
            ((45, 212, 191), (245, 158, 11), (9, 9, 11))
        } else {
            ((13, 148, 136), (217, 119, 6), (255, 255, 255))
        };
        // 0.2、0.333…：四捨五入到小數三位，顏色字串才不會帶浮點尾巴
        let fill_of = |color, score: u32| {
            let alpha = ((0.2 + 0.8 * score as f64 / 6.0) * 1000.0).round() / 1000.0;
            rgba(color, alpha)
        };
        let (top, left, right) = ((100.0, 12.0), (16.0, 168.0), (184.0, 168.0));
        let (m_tl, m_tr, m_lr) = ((58.0, 90.0), (142.0, 90.0), (100.0, 168.0));
        let tri = |p: [(f64, f64); 3]| {
            vec![
                PathOp::MoveTo(p[0].0 * k, p[0].1 * k),
                PathOp::LineTo(p[1].0 * k, p[1].1 * k),
                PathOp::LineTo(p[2].0 * k, p[2].1 * k),
                PathOp::LineTo(p[0].0 * k, p[0].1 * k),
            ]
        };
        let mut out = Vec::new();
        let mut block = |path: Vec<PathOp>, fill: String| {
            out.push(Prim::Fill {
                path: path.clone(),
                color: fill,
            });
            out.push(Prim::Stroke {
                path,
                color: rgba(t.foreground, 0.15),
                width: 0.75 * k,
                dash: vec![],
                cap: LineCap::Butt,
            });
        };
        let corners = [
            ([top, m_tl, m_tr], accent, self.consistency, (100.0, 64.0)),
            ([left, m_tl, m_lr], t.up, self.win, (58.0, 146.0)),
            ([right, m_tr, m_lr], warning, self.pl, (142.0, 146.0)),
        ];
        for (pts, color, score, _) in corners {
            block(tri(pts), fill_of(color, score));
        }
        block(tri([m_tl, m_tr, m_lr]), rgba(t.surface2, 1.0));
        let mut label = |s: String, at: (f64, f64), size: f64, weight: &str, fam: &str, color| {
            out.push(Prim::Text {
                text: s,
                x: at.0 * k,
                y: at.1 * k,
                font: make_font(size, fam, Some(weight)),
                color,
                align: TextAlign::Center,
                baseline: TextBaseline::Alphabetic,
            });
        };
        let page = [back.0, back.1, back.2].map(f64::from);
        for (_, color, score, at) in corners {
            let ink = if score >= 4 { back } else { color };
            let ink = readable(&rgba(ink, 1.0), &fill_of(color, score), page);
            label(score.to_string(), at, 17.0 * k, "700", MONO, ink);
        }
        let total = self.consistency + self.win + self.pl;
        label(
            total.to_string(),
            (100.0, 131.0),
            20.0 * k,
            "800",
            MONO,
            rgba(t.foreground, 1.0),
        );
        label(
            "/ 18".into(),
            (100.0, 144.0),
            (7.0 * k).max(11.0),
            "400",
            SANS,
            readable(&rgba(t.muted, 1.0), &rgba(t.surface2, 1.0), page),
        );
        out
    }
}

/// 持股熱力格的一檔
#[derive(Clone, Debug, PartialEq)]
pub struct GainTile {
    pub code: String,
    /// 名稱（沒有就代號）
    pub label: String,
    /// 未實現損益（後端算的）
    pub gain: f64,
    /// 市值
    pub worth: f64,
}

/// 帳務績效的持股熱力格（電腦 qt-desktop books.rs `heat_card` 那張，手機照同一張畫）：
/// 一檔一塊、換行排（CSS flex-wrap：基準寬 90、gap 4），市值越大分到越多剩下的寬；
/// 顏色＝未實現損益，賺紅賠綠，透明度 0.25＋0.6×(|損益|／最大的|損益|)。格內第一行名稱、第二行損益。
#[derive(Clone)]
pub struct GainTiles {
    pub width: f64,
    pub tiles: Vec<GainTile>,
    /// 隱藏金額（顏色留著）
    pub hide: bool,
    pub dark: bool,
}

impl GainTiles {
    const BASIS: f64 = 90.0;
    const GAP: f64 = 4.0;
    const H: f64 = 44.0;
    const PX: f64 = 8.0;

    /// 每塊 (x, y, w)，跟 `tiles` 同順序；高都是 44
    fn layout(&self) -> Vec<(f64, f64, f64)> {
        let total = (self.tiles.iter().map(|t| t.worth.max(0.0)).sum::<f64>()).max(1e-9);
        let grow: Vec<f64> = (self.tiles.iter())
            .map(|t| t.worth.max(0.0) / total * 10.0 + 0.1)
            .collect();
        let mut out = Vec::with_capacity(grow.len());
        let (mut start, mut y) = (0, 0.0);
        while start < grow.len() {
            // 這一行放得下幾塊（至少一塊）
            let mut end = start + 1;
            while end < grow.len()
                && (end - start + 1) as f64 * (Self::BASIS + Self::GAP) - Self::GAP <= self.width
            {
                end += 1;
            }
            let n = (end - start) as f64;
            let free = (self.width - n * Self::BASIS - (n - 1.0) * Self::GAP).max(0.0);
            let g: f64 = grow[start..end].iter().sum();
            let mut x = 0.0;
            for gi in &grow[start..end] {
                let w = Self::BASIS + free * gi / g;
                out.push((x, y, w));
                x += w + Self::GAP;
            }
            y += Self::H + Self::GAP;
            start = end;
        }
        out
    }

    pub fn height(&self) -> f64 {
        self.layout().last().map_or(0.0, |l| l.1 + Self::H)
    }

    /// 點到哪一檔（`tiles` 的索引）
    pub fn hit(&self, x: f64, y: f64) -> Option<usize> {
        (self.layout().iter())
            .position(|&(lx, ly, w)| x >= lx && x < lx + w && y >= ly && y < ly + Self::H)
    }

    pub fn render(&self, m: &dyn TextMeasurer) -> Vec<Prim> {
        let t = theme(self.dark);
        let max = (self.tiles.iter().map(|t| t.gain.abs()).fold(0.0, f64::max)).max(1e-9);
        let (sans, mono) = (make_font(12.0, SANS, None), make_font(12.0, MONO, None));
        let ink = rgba(t.foreground, 1.0);
        let mut out = Vec::new();
        for (tile, (x, y, w)) in self.tiles.iter().zip(self.layout()) {
            let a = 0.25 + 0.6 * tile.gain.abs() / max;
            let tone = if tile.gain >= 0.0 { t.up } else { t.down };
            out.push(round_rect(x, y, w, Self::H, rgba(tone, a)));
            let room = w - Self::PX * 2.0;
            let mut label = tile.label.clone();
            if measure_text(m, &label, &sans) > room {
                label.pop();
                while !label.is_empty() && measure_text(m, &format!("{label}…"), &sans) > room {
                    label.pop();
                }
                label.push('…');
            }
            let money = if self.hide {
                "••••".into()
            } else if tile.gain.abs() < 0.5 {
                "0".into()
            } else {
                grouped(tile.gain, true)
            };
            for (s, f, row) in [(label, &sans, 0.0), (money, &mono, 1.0)] {
                out.push(text(
                    s,
                    x + Self::PX,
                    y + 4.0 + 9.0 + row * 18.0,
                    f.clone(),
                    ink.clone(),
                    TextAlign::Left,
                ));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::text::FixedWidthMeasurer;

    fn row(label: &str, count: u32, tone: f64) -> DistRow {
        DistRow {
            label: label.into(),
            count,
            pct: count as f64 * 10.0,
            tone,
        }
    }

    fn fills(out: &[Prim]) -> Vec<(f64, f64, f64, &str)> {
        out.iter()
            .filter_map(|p| match p {
                Prim::Fill { path, color } => match path[0] {
                    PathOp::RoundRect(x, y, w, ..) => Some((x, y, w, color.as_str())),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    #[test]
    fn dist_bars_scale_to_largest_and_split_at_break_even() {
        let d = DistBars {
            width: 420.0,
            rows: vec![
                row("大勝", 2, 0.8),
                row("微利", 4, 0.3),
                row("停損", 0, -0.4),
            ],
            gains: Some(2),
            selected: None,
            dark: true,
        };
        // 長條區：420 − 4 − 128 − 8 − 8 − 80 − 4 = 188，從 x=140 開始
        let out = d.render(&FixedWidthMeasurer);
        let f = fills(&out);
        assert_eq!(
            f,
            vec![
                (140.0, 4.0, 188.0, "rgba(20, 20, 22, 0.5)"),
                (140.0, 4.0, 94.0, "rgba(239, 83, 80, 0.8)"),
                (140.0, 34.0, 188.0, "rgba(20, 20, 22, 0.5)"),
                (140.0, 34.0, 188.0, "rgba(239, 83, 80, 0.3)"),
                // 第三列在 Break-even（27＋2）後面；0 筆只有淡掉的底、沒有長條
                (140.0, 93.0, 188.0, "rgba(20, 20, 22, 0.25)"),
            ]
        );
        assert_eq!(d.height(), 117.0);
        assert_eq!(d.hit(10.0, 30.0), Some(1));
        assert_eq!(d.hit(10.0, 29.0), None); // 兩列中間的縫
        assert_eq!(d.hit(10.0, 70.0), None); // Break-even 那條
        assert_eq!(d.hit(10.0, 100.0), None); // 0 筆點不到
        let texts: Vec<_> = out
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, x, y, .. } => Some((text.as_str(), *x, *y)),
                _ => None,
            })
            .collect();
        // 「(20.0%)」7 字 × 7.2 = 50.4；筆數在它左邊 4px
        assert_eq!(texts[1], ("2", 416.0 - 50.4 - 4.0, 14.0));
        assert_eq!(texts[2], ("(20.0%)", 416.0, 14.0));
        assert_eq!(*texts.last().unwrap(), ("Break-even", 210.0, 73.5));
    }

    #[test]
    fn dist_bars_selected_row_and_loss_color() {
        let d = DistBars {
            width: 420.0,
            rows: vec![row("停損", 3, -0.7)],
            gains: None,
            selected: Some(0),
            dark: false,
        };
        let out = d.render(&FixedWidthMeasurer);
        let f = fills(&out);
        assert_eq!(f[0], (0.0, 0.0, 420.0, "rgb(247, 247, 248)"));
        assert_eq!(f[2], (140.0, 4.0, 188.0, "rgba(22, 163, 74, 0.7)"));
        assert!(out
            .iter()
            .any(|p| matches!(p, Prim::Stroke { color, .. } if color == "#0d9488")));
        assert_eq!(d.height(), 28.0);
    }

    fn cal(days: &[(u32, f64, u32)]) -> MonthCalendar {
        MonthCalendar {
            width: 300.0,
            year: 2026,
            month: 8,
            days: days
                .iter()
                .map(|&(day, net, count)| CalendarDay { day, net, count })
                .collect(),
            invested: None,
            hide: false,
            dark: true,
        }
    }

    #[test]
    fn calendar_puts_days_in_weekday_columns() {
        // 2026-08-01 是週六：第一列從 8/3（一）開始；8/31 是週一，自己一列，共 5 列
        let c = cal(&[(3, 1000.0, 1), (7, -3000.0, 2), (31, 500.0, 1), (1, 9.0, 1)]);
        let cells = c.cells();
        // 表格從 16＋6＋19 = 41 開始，每欄寬 50、每列 36
        assert_eq!(
            cells,
            vec![
                CalendarCell {
                    index: 0,
                    x: 2.0,
                    y: 43.0,
                    w: 46.0,
                    h: 32.0
                },
                CalendarCell {
                    index: 1,
                    x: 202.0,
                    y: 43.0,
                    w: 46.0,
                    h: 32.0
                },
                CalendarCell {
                    index: 2,
                    x: 2.0,
                    y: 187.0,
                    w: 46.0,
                    h: 32.0
                },
            ]
        );
        assert_eq!(c.height(), 41.0 + 5.0 * 36.0);
        assert_eq!(c.hit(210.0, 50.0), Some(1));
        assert_eq!(c.hit(60.0, 50.0), None);
    }

    /// 深淺兩套、三種深淺的紅底綠底：格子裡的字對底色的對比都有 4.5（`readable` 不用再換）
    #[test]
    fn calendar_cell_text_is_readable_on_its_fill() {
        for dark in [true, false] {
            let mut c = cal(&[
                (3, 100.0, 1),
                (4, 500.0, 1),
                (5, 1000.0, 1),
                (10, -100.0, 1),
                (11, -500.0, 1),
                (12, -1000.0, 1),
            ]);
            c.dark = dark;
            let mut fill = String::new();
            let mut seen = 0;
            for p in c.render() {
                match p {
                    Prim::Fill { color, .. } => fill = color,
                    // 週合計靠右、在素底上，不算
                    Prim::Text {
                        text, color, align, ..
                    } if align == TextAlign::Center
                        && !fill.is_empty()
                        && (text.ends_with('k') || text.ends_with('筆')) =>
                    {
                        // 同一張月曆只有一種字色
                        assert_eq!(color, if dark { "#ffffff" } else { "#000000" }, "{text}");
                        assert_eq!(
                            readable(&color, &fill, page(dark)),
                            color,
                            "{text} {color} on {fill} dark={dark}"
                        );
                        seen += 1;
                    }
                    _ => {}
                }
            }
            assert_eq!(seen, 12);
        }
    }

    #[test]
    fn calendar_colors_by_share_of_month_max_and_sums_weeks() {
        let c = cal(&[(3, 1000.0, 1), (7, -3000.0, 2), (12, 1250.0, 3)]);
        let out = c.render();
        let f = fills(&out);
        assert_eq!(
            f.iter().map(|x| x.3).collect::<Vec<_>>(),
            vec![
                "rgba(239, 83, 80, 0.3)",  // 1000/3000 = 0.333… > 0.33
                "rgba(38, 166, 154, 0.5)", // 最大
                "rgba(239, 83, 80, 0.3)",  // 0.4167
            ]
        );
        let texts: Vec<_> = out
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, color, .. } => Some((text.as_str(), color.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(texts[0].0, "2026 年 8 月");
        assert_eq!(texts[1], ("-750", "rgb(38, 166, 154)"));
        // 格子裡的字在自己的底色上看得清（顏色見 calendar_cell_text_is_readable_on_its_fill）
        assert!(texts.iter().any(|t| t.0 == "-3k"));
        assert!(texts.iter().any(|t| t.0 == "1.3k")); // 1250 → 12.5 四捨五入 13 → 1.3k
        assert!(texts.iter().any(|t| t.0 == "2 筆"));
        // 週合計：第一週 1000 − 3000、第二週 1250
        assert!(texts.contains(&("-2,000", "rgb(38, 166, 154)")));
        assert!(texts.contains(&("+1,250", "rgb(239, 83, 80)")));
    }

    #[test]
    fn calendar_hide_keeps_counts_only_and_invested_adds_a_line() {
        let mut c = cal(&[(3, 1000.0, 1)]);
        c.hide = true;
        c.invested = Some(50_000.0);
        let out = c.render();
        let texts: Vec<_> = out
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, y, .. } => Some((text.as_str(), *y)),
                _ => None,
            })
            .collect();
        assert_eq!(texts[1].0, "••••");
        assert_eq!(texts[2], ("投入 ••••", 25.5));
        assert_eq!(texts[3], ("平倉報酬 +2.00%", 25.5));
        assert!(!texts.iter().any(|t| t.0 == "1k" || t.0 == "+1,000"));
        // 多一行後表格往下 17；只有筆數時放格子正中間
        assert!(texts.contains(&("1 筆", 41.0 + 17.0 + 2.0 + 16.0)));
        assert!(texts.contains(&("••", 41.0 + 17.0 + 2.0 + 16.0)));
    }

    #[test]
    fn calendar_without_count_centers_amount_and_uses_11px() {
        let mut c = cal(&[(3, 1000.0, 1)]);
        c.days[0].count = 0;
        let out = c.render();
        let texts: Vec<_> = out
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, y, font, .. } => Some((text.as_str(), *y, font.as_str())),
                _ => None,
            })
            .collect();
        assert!(!texts.iter().any(|t| t.0.ends_with("筆")));
        let amount = texts.iter().find(|t| t.0 == "1k").unwrap();
        assert_eq!(amount.1, 43.0 + 16.0);
        assert!(texts
            .iter()
            .all(|t| !t.2.contains("10px") && !t.2.contains("8px")));
        c.days[0].count = 1;
        let out = c.render();
        assert!(out.iter().any(
            |p| matches!(p, Prim::Text { text, y, font, .. } if text == "1 筆" && *y == 43.0 + 22.0 && font.contains("11px"))
        ));
        assert!(out
            .iter()
            .any(|p| matches!(p, Prim::Text { text, y, .. } if text == "1k" && *y == 43.0 + 11.0)));
    }

    #[test]
    fn trifecta_blocks_scale_with_width_and_fade_by_score() {
        let t = Trifecta {
            width: 400.0,
            consistency: 6,
            win: 3,
            pl: 0,
            dark: true,
        };
        assert_eq!(t.height(), 360.0);
        let out = t.render();
        let blocks: Vec<_> = out
            .iter()
            .filter_map(|p| match p {
                Prim::Fill { path, color } => Some((path.clone(), color.as_str())),
                _ => None,
            })
            .collect();
        // 上：頂點 (100,12)、兩邊中點 (58,90)、(142,90)，放大兩倍；滿分不透明
        assert_eq!(
            blocks[0],
            (
                vec![
                    PathOp::MoveTo(200.0, 24.0),
                    PathOp::LineTo(116.0, 180.0),
                    PathOp::LineTo(284.0, 180.0),
                    PathOp::LineTo(200.0, 24.0),
                ],
                "rgb(45, 212, 191)"
            )
        );
        // 3 分：0.2 + 0.8 × 0.5 = 0.6；0 分：0.2
        assert_eq!(blocks[1].1, "rgba(239, 83, 80, 0.6)");
        assert_eq!(blocks[1].0[0], PathOp::MoveTo(32.0, 336.0));
        assert_eq!(blocks[2].1, "rgba(245, 158, 11, 0.2)");
        assert_eq!(blocks[2].0[0], PathOp::MoveTo(368.0, 336.0));
        assert_eq!(blocks[3].1, "rgb(20, 20, 22)");
        let texts: Vec<_> = out
            .iter()
            .filter_map(|p| match p {
                Prim::Text {
                    text,
                    x,
                    y,
                    color,
                    font,
                    ..
                } => Some((text.as_str(), *x, *y, color.as_str(), font.as_str())),
                _ => None,
            })
            .collect();
        // 滿分那塊底色是實色，字用背景色；其他用自己的色
        assert_eq!(
            (texts[0].0, texts[0].1, texts[0].2, texts[0].3),
            ("6", 200.0, 128.0, "rgb(9, 9, 11)")
        );
        // 紅字疊紅底分不開：換白字
        assert_eq!(texts[1].3, "#ffffff");
        assert_eq!(texts[2].3, "rgb(245, 158, 11)");
        assert_eq!((texts[3].0, texts[3].1, texts[3].2), ("9", 200.0, 262.0));
        assert!(texts[3].4.contains("40px"), "{}", texts[3].4);
        assert!(texts[4].4.contains("14px"), "{}", texts[4].4);
        // 小張的時候「/ 18」不小於 11px；超過 6 分也是實色
        let small = Trifecta {
            width: 200.0,
            consistency: 9,
            win: 4,
            pl: 3,
            dark: false,
        }
        .render();
        assert!(small.iter().any(
            |p| matches!(p, Prim::Text { text, font, .. } if text == "/ 18" && font.contains("11px"))
        ));
        assert!(matches!(&small[0], Prim::Fill { color, .. } if color == "rgb(13, 148, 136)"));
        let ink = |s: &str| {
            small
                .iter()
                .find_map(|p| match p {
                    Prim::Text { text, color, .. } if text == s => Some(color.clone()),
                    _ => None,
                })
                .unwrap()
        };
        // 白字在這塊淺色的底上也分不開
        assert_eq!(ink("4"), "#000000");
        // 橘字疊淡橘底分不開：換黑字
        assert_eq!(ink("3"), "#000000");
    }
    #[test]
    fn gain_tiles_wrap_grow_by_worth_and_fade_by_gain() {
        let tile = |code: &str, gain: f64, worth: f64| GainTile {
            code: code.into(),
            label: code.into(),
            gain,
            worth,
        };
        let g = GainTiles {
            width: 300.0,
            // 一行放得下 3 塊（3×90＋2×4＝278），第 4 塊換行獨佔一行
            tiles: vec![
                tile("A", 1000.0, 800.0),
                tile("B", -500.0, 100.0),
                tile("C", 0.0, 100.0),
                tile("D", 250.0, 0.0),
            ],
            hide: false,
            dark: false,
        };
        let l = g.layout();
        // 剩 22：A 的 grow 8.1、B／C 1.1 → 22×8.1/10.3
        assert!((l[0].2 - (90.0 + 22.0 * 8.1 / 10.3)).abs() < 1e-9, "{l:?}");
        assert!((l[1].0 - (l[0].2 + 4.0)).abs() < 1e-9);
        assert_eq!((l[3].0, l[3].1, l[3].2), (0.0, 48.0, 300.0));
        assert_eq!(g.height(), 92.0);
        assert_eq!(g.hit(1.0, 50.0), Some(3));
        assert_eq!(g.hit(1.0, 45.0), None);
        let p = g.render(&FixedWidthMeasurer);
        let fill = |i: usize| match &p[i * 3] {
            Prim::Fill { color, .. } => color.clone(),
            _ => panic!(),
        };
        assert_eq!(fill(0), "rgba(220, 38, 38, 0.85)");
        assert_eq!(fill(1), "rgba(22, 163, 74, 0.55)");
        assert_eq!(fill(2), "rgba(220, 38, 38, 0.25)");
        let texts: Vec<&str> = (p.iter())
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts[1], "+1,000");
        assert_eq!(texts[3], "-500");
        assert_eq!(texts[5], "0");
    }
    /// 剛好放得下 3 塊時不換行；名字放不下截短補「…」；字的位置；0.5 元算 +1；比基準寬還窄也放一塊
    #[test]
    fn gain_tiles_edges() {
        let tile = |label: &str, gain: f64| GainTile {
            code: label.into(),
            label: label.into(),
            gain,
            worth: 1.0,
        };
        let mut g = GainTiles {
            width: 278.0,
            tiles: vec![
                tile("0123456789", 0.5),
                tile("ABCDEFGHIJK", -1.0),
                tile("C", 1.0),
            ],
            hide: false,
            dark: false,
        };
        assert_eq!(
            g.layout(),
            vec![(0.0, 0.0, 90.0), (94.0, 0.0, 90.0), (188.0, 0.0, 90.0)]
        );
        assert_eq!(g.hit(94.0, 0.0), Some(1));
        assert_eq!(g.hit(90.0, 0.0), None);
        assert_eq!(g.hit(1.0, 44.0), None);
        let texts = |g: &GainTiles| -> Vec<(String, f64, f64)> {
            (g.render(&FixedWidthMeasurer).into_iter())
                .filter_map(|p| match p {
                    Prim::Text { text, x, y, .. } => Some((text, x, y)),
                    _ => None,
                })
                .collect()
        };
        let t = texts(&g);
        // 一個字 7.2，格內可寫 90−16＝74：10 個字放得下，11 個截成 9 個＋「…」
        assert_eq!(t[0], ("0123456789".into(), 8.0, 13.0));
        assert_eq!(t[1], ("+1".into(), 8.0, 31.0));
        assert_eq!(t[2], ("ABCDEFGHI…".into(), 102.0, 13.0));
        g.hide = true;
        assert_eq!(texts(&g)[3].0, "••••");
        g.width = 80.0;
        g.tiles.truncate(1);
        assert_eq!(g.layout(), vec![(0.0, 0.0, 90.0)]);
    }
}
