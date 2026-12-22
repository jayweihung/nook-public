//! GDS 版圖（#680 7d）：把 core 照視窗裁好的多邊形、點、文字畫成 qt-chart 的 Prim（CSS 像素、pr=1）。
//! 一個圖層一個半透明填色＋一條外框（多邊形合成一條路徑，不是一個一個 Prim）；比一個像素小的 core 已經合成點。
//! 座標是資料庫單位、y 朝上：畫的時候先減視窗左下角、除 `db_per_px`，再把 y 翻成朝下。
//! 型別跟 core 的 gds.rs 欄位一樣（core 不依賴這個 crate、這邊也不依賴 core），桌面那邊一行對一行 map；
//! `points` 直接借 core 的，不複製。
use qt_chart::render::text::{make_font, TextMeasurer};
use qt_chart::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};

use crate::stats::Colors;

/// 一個多邊形：`points[start..start+len]`，最後一點不重複第一點
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Poly {
    /// layers 的索引
    pub layer: usize,
    pub start: usize,
    pub len: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dot {
    pub layer: usize,
    pub at: [i32; 2],
}

#[derive(Clone, Copy, Debug)]
pub struct Label<'a> {
    pub layer: usize,
    pub at: [i32; 2],
    pub text: &'a str,
}

/// core 的 LayoutView 加上圖層表和哪些圖層開著
pub struct Frame<'a> {
    /// 視窗左下角（資料庫單位）
    pub x0: f64,
    pub y0: f64,
    pub db_per_px: f64,
    /// 一個資料庫單位是幾個使用者單位（比例尺用）
    pub db_in_user: f64,
    /// 比例尺的單位字，例如 "µm"
    pub unit: &'a str,
    /// (layer, datatype)，跟 polygons 的 layer 索引一一對應
    pub layers: &'a [(i16, i16)],
    pub visible: &'a [bool],
    pub points: &'a [[i32; 2]],
    pub polygons: &'a [Poly],
    pub dots: &'a [Dot],
    pub texts: &'a [Label<'a>],
    /// 檔太大被截掉：畫面左上寫「已截斷」
    pub truncated: bool,
    /// core 說這個視窗太擠（多邊形太多、多的已合成點）：畫「放大看細節」，也不畫外框省一半路徑
    pub crowded: bool,
}

/// 圖層色盤：深淺主題都看得清的中間調，照 (layer, datatype) 挑，同一層永遠同一色
const PALETTE: [u32; 12] = [
    0x4e79a7, 0xf28e2b, 0xe15759, 0x76b7b2, 0x59a14f, 0xedc948, 0xb07aa1, 0xff9da7, 0x9c755f,
    0x86bc4b, 0x5778a4, 0xd37295,
];

/// 一個圖層的顏色（圖例也用這個）；相鄰的層編號跳 5 格色盤，常見的 1～6 層都不同色
pub fn layer_color(layer: i16, datatype: i16) -> u32 {
    let k = (i32::from(layer) * 5 + i32::from(datatype) * 7).rem_euclid(PALETTE.len() as i32);
    PALETTE[k as usize]
}

/// SkyWater sky130 常用圖層的名字（範例的版圖都是 sky130：標準元件庫、TinyTapeout）；
/// 圖層清單寫「met1 68/20」，比只有編號好認。datatype 5 是標字、16 是接腳（diff／tap 例外：65/6、65/5）；不在表裡的回 None，只寫編號
pub fn sky130_name(layer: i16, datatype: i16) -> Option<String> {
    let base = |l: i16| -> Option<&'static str> {
        Some(match l {
            64 => "nwell",
            65 => "diff",
            66 => "poly",
            67 => "li1",
            68 => "met1",
            69 => "met2",
            70 => "met3",
            71 => "met4",
            72 => "met5",
            _ => return None,
        })
    };
    let n = match (layer, datatype) {
        (65, 44) => "tap",
        // diff 的標字是 65/6；65/5 是 tap 的標字（官方 tap.label 65:5），不走下面 datatype 5 的通則
        (65, 5) => "tap 標字",
        (65, 6) => "diff 標字",
        (66, 44) => "licon1",
        (67, 44) => "mcon",
        (68, 44) => "via",
        (69, 44) => "via2",
        (70, 44) => "via3",
        (71, 44) => "via4",
        (78, 44) => "hvtp",
        (81, 4) => "areaid.sc",
        (93, 44) => "nsdm",
        (94, 20) => "psdm",
        (95, 20) => "npc",
        // 官方 prBndry.boundary 是 235/4（TinyTapeout 範例都有）；236/0 官方表沒有，但標準元件每個 cell 剛好一個，當外框
        (235, 4) | (236, 0) => "prBoundary",
        (l, 20) => base(l)?,
        (l, 5) => return base(l).map(|b| format!("{b} 標字")),
        (l, 16) => return base(l).map(|b| format!("{b} 接腳")),
        _ => return None,
    };
    Some(n.into())
}

fn rgba(c: u32, a: f64) -> String {
    format!(
        "rgba({}, {}, {}, {a})",
        (c >> 16) & 0xff,
        (c >> 8) & 0xff,
        c & 0xff
    )
}

fn css(c: u32) -> String {
    format!("#{:06x}", c & 0xff_ffff)
}

/// 標籤最多畫幾個（太多字畫了也看不清，還拖慢）
const MAX_LABELS: usize = 300;
/// 字底下墊的背景透明度
const PAD_ALPHA: f64 = 0.65;
/// 上方提示（放大看細節、已截斷）的基線：在格線座標那一列（基線 11）下面
const NOTE_Y: f64 = 28.0;
const FONT_PX: f64 = 10.0;

fn font() -> String {
    make_font(FONT_PX, "sans-serif", None)
}

/// 比例尺挑 1、2、5 × 10^k 個使用者單位，約 80 像素長
fn nice_len(user_per_px: f64) -> f64 {
    let want = (user_per_px * 80.0).max(f64::MIN_POSITIVE);
    let mag = 10f64.powf(want.log10().floor());
    let m = want / mag;
    mag * if m <= 1.5 {
        1.0
    } else if m <= 3.5 {
        2.0
    } else if m <= 7.5 {
        5.0
    } else {
        10.0
    }
}

fn num(x: f64) -> String {
    if x >= 1.0 && x.fract() == 0.0 {
        format!("{}", x as u64)
    } else {
        format!("{x}")
    }
}

/// 使用者單位的數字：最多 6 位小數、去掉尾端 0（座標標籤、尺規用）
fn fmt_user(v: f64) -> String {
    // + 0.0 把 -0 變成 0
    let s = format!("{:.6}", v + 0.0);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// 圖例：右上角一欄，每層一行（色塊＋「層/資料型別」），關掉的層變淡；最多這麼多行，多的不列
const LEGEND_MAX: usize = 24;
const LEGEND_ROW: f64 = 16.0;
const LEGEND_W: f64 = 64.0;
const LEGEND_PAD: f64 = 6.0;

impl Frame<'_> {
    /// 圖例畫在 w 寬的畫面右上角
    pub fn legend(&self, w: f64, c: &Colors) -> Vec<Prim> {
        let x = w - LEGEND_W - LEGEND_PAD;
        let mut out = vec![];
        for (i, &(l, d)) in self.layers.iter().take(LEGEND_MAX).enumerate() {
            let y = LEGEND_PAD + i as f64 * LEGEND_ROW;
            let a = if self.on(i) { 1.0 } else { 0.35 };
            out.push(Prim::Rect {
                x,
                y: y + 3.0,
                w: 10.0,
                h: 10.0,
                color: rgba(layer_color(l, d), a),
            });
            out.push(Prim::Text {
                text: format!("{l}/{d}"),
                x: x + 15.0,
                y: y + 12.0,
                font: font(),
                color: rgba(if self.on(i) { c.fg } else { c.muted }, a),
                align: TextAlign::Left,
                baseline: TextBaseline::Alphabetic,
            });
        }
        out
    }

    /// 點在圖例哪一行（切換那層開關）；沒點到回 None
    pub fn legend_at(&self, w: f64, x: f64, y: f64) -> Option<usize> {
        let x0 = w - LEGEND_W - LEGEND_PAD;
        if x < x0 || x > x0 + LEGEND_W || y < LEGEND_PAD {
            return None;
        }
        let i = ((y - LEGEND_PAD) / LEGEND_ROW) as usize;
        (i < self.layers.len().min(LEGEND_MAX)).then_some(i)
    }

    /// 座標格線：上緣和左緣每隔一個漂亮的使用者單位畫一條淡線、寫座標（µm）；比例不對時回空
    pub fn grid(&self, w: f64, h: f64, c: &Colors) -> Vec<Prim> {
        let user_per_px = self.db_per_px * self.db_in_user;
        if !(user_per_px.is_finite() && user_per_px > 0.0 && self.db_in_user > 0.0) {
            return vec![];
        }
        let step_db = nice_len(user_per_px) / self.db_in_user;
        let (f, line) = (font(), rgba(c.line, 0.6));
        let mut out = vec![];
        // 版圖亮的時候淡色字看不清：底下墊一塊半透明背景（字只有數字、負號、小數點，寬度用估的）
        let pad = rgba(c.bg, PAD_ALPHA);
        let mut label = |text: String, x: f64, y: f64, align| {
            out.push(Prim::Rect {
                x: x - 2.0,
                y: y - FONT_PX,
                w: text.chars().count() as f64 * FONT_PX * 0.6 + 4.0,
                h: FONT_PX + 3.0,
                color: pad.clone(),
            });
            out.push(Prim::Text {
                text,
                x,
                y,
                font: f.clone(),
                color: css(c.muted),
                align,
                baseline: TextBaseline::Alphabetic,
            });
        };
        let mut lines = vec![];
        // 垂直線：x = 視窗左邊起第一個 step 的倍數
        let mut k = (self.x0 / step_db).ceil();
        let mut n = 0;
        while let Some(x) = Some((k * step_db - self.x0) / self.db_per_px).filter(|x| *x <= w) {
            n += 1;
            if n > 500 {
                break;
            }
            lines.push(Prim::Rect {
                x,
                y: 0.0,
                w: 1.0,
                h,
                color: line.clone(),
            });
            label(
                fmt_user(k * step_db * self.db_in_user),
                x + 3.0,
                11.0,
                TextAlign::Left,
            );
            k += 1.0;
        }
        // 水平線：y 朝上，視窗上緣是 y0 + h*db_per_px
        let top = self.y0 + h * self.db_per_px;
        let mut k = (top / step_db).floor();
        let mut n = 0;
        while let Some(y) = Some((top - k * step_db) / self.db_per_px).filter(|y| *y <= h) {
            n += 1;
            if n > 500 {
                break;
            }
            lines.push(Prim::Rect {
                x: 0.0,
                y,
                w,
                h: 1.0,
                color: line.clone(),
            });
            // 左下角留給比例尺，不寫座標字
            if y < h - 32.0 {
                label(
                    fmt_user(k * step_db * self.db_in_user),
                    3.0,
                    y - 3.0,
                    TextAlign::Left,
                );
            }
            k -= 1.0;
        }
        lines.extend(out);
        lines
    }

    /// 尺規：螢幕 a 到 b 一條線，兩端小橫桿，中間寫距離（使用者單位）；a、b 重合回空
    pub fn ruler(
        &self,
        a: (f64, f64),
        b: (f64, f64),
        c: &Colors,
        m: &dyn TextMeasurer,
    ) -> Vec<Prim> {
        let d_px = (b.0 - a.0).hypot(b.1 - a.1);
        let user = d_px * self.db_per_px * self.db_in_user;
        if !(user.is_finite() && d_px >= 1.0) {
            return vec![];
        }
        let f = font();
        // 資料庫精度 0.001 µm，三位小數就夠
        let text = format!(
            "{} {}",
            fmt_user((user * 1000.0).round() / 1000.0),
            self.unit
        );
        let tw = m.measure(&text, &f).width + 10.0;
        let (mx, my) = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
        vec![
            Prim::Stroke {
                path: vec![PathOp::MoveTo(a.0, a.1), PathOp::LineTo(b.0, b.1)],
                color: css(c.accent),
                width: 1.5,
                dash: vec![4.0, 3.0],
                cap: LineCap::Butt,
            },
            Prim::Rect {
                x: a.0 - 3.0,
                y: a.1 - 3.0,
                w: 6.0,
                h: 6.0,
                color: css(c.accent),
            },
            Prim::Rect {
                x: b.0 - 3.0,
                y: b.1 - 3.0,
                w: 6.0,
                h: 6.0,
                color: css(c.accent),
            },
            Prim::Rect {
                x: mx - tw / 2.0,
                y: my - 18.0,
                w: tw,
                h: 16.0,
                color: css(c.accent),
            },
            Prim::Text {
                text,
                x: mx,
                y: my - 6.0,
                font: f,
                color: css(c.bg),
                align: TextAlign::Center,
                baseline: TextBaseline::Alphabetic,
            },
        ]
    }

    fn on(&self, layer: usize) -> bool {
        self.visible.get(layer).copied().unwrap_or(true)
    }

    fn px(&self, h: f64, p: [i32; 2]) -> (f64, f64) {
        let s = self.db_per_px.max(f64::MIN_POSITIVE);
        (
            (f64::from(p[0]) - self.x0) / s,
            h - (f64::from(p[1]) - self.y0) / s,
        )
    }

    /// 畫 w×h 的版圖；先畫圖層（編號小的在下），再點、標籤、比例尺
    pub fn prims(&self, w: f64, h: f64, c: &Colors, m: &dyn TextMeasurer) -> Vec<Prim> {
        self.prims_alpha(w, h, c, m, 0.4)
    }

    /// 同 `prims`，圖層填色的不透明度自己給（0～1，圖層面板的滑桿）
    pub fn prims_alpha(
        &self,
        w: f64,
        h: f64,
        c: &Colors,
        m: &dyn TextMeasurer,
        alpha: f64,
    ) -> Vec<Prim> {
        let mut out = vec![];
        let color = |layer: usize| {
            let (l, d) = self.layers.get(layer).copied().unwrap_or((0, 0));
            layer_color(l, d)
        };
        let mut paths: Vec<Vec<PathOp>> = vec![vec![]; self.layers.len().max(1)];
        for p in self.polygons.iter().filter(|p| self.on(p.layer)) {
            let Some(pts) = self.points.get(p.start..p.start.saturating_add(p.len)) else {
                continue;
            };
            let Some(path) = paths.get_mut(p.layer) else {
                continue;
            };
            for (i, q) in pts.iter().enumerate() {
                let (x, y) = self.px(h, *q);
                path.push(if i == 0 {
                    PathOp::MoveTo(x, y)
                } else {
                    PathOp::LineTo(x, y)
                });
            }
            if !pts.is_empty() {
                path.push(PathOp::Close);
            }
        }
        for (layer, path) in paths.into_iter().enumerate() {
            if path.is_empty() {
                continue;
            }
            out.push(Prim::Fill {
                path: path.clone(),
                color: rgba(color(layer), alpha.clamp(0.05, 1.0)),
            });
            if self.crowded {
                continue;
            }
            out.push(Prim::Stroke {
                path,
                color: rgba(color(layer), 0.95),
                width: 1.0,
                dash: vec![],
                cap: LineCap::Butt,
            });
        }
        for d in self.dots.iter().filter(|d| self.on(d.layer)) {
            let (x, y) = self.px(h, d.at);
            out.push(Prim::Rect {
                x: x - 0.75,
                y: y - 0.75,
                w: 1.5,
                h: 1.5,
                color: rgba(color(d.layer), 0.95),
            });
        }
        let f = font();
        // 已畫標籤占的框（左、上、右、下）；疊到的就不畫，先到的留著
        let mut used: Vec<[f64; 4]> = vec![];
        for t in self.texts.iter().filter(|t| self.on(t.layer)) {
            if used.len() >= MAX_LABELS {
                break;
            }
            let (x, y) = self.px(h, t.at);
            if (0.0..=w).contains(&x) && (0.0..=h).contains(&y) {
                let s = m.measure(t.text, &f);
                let r = [
                    x + 2.0,
                    y - 2.0 - s.ascent,
                    x + 2.0 + s.width,
                    y - 2.0 + s.descent,
                ];
                if used
                    .iter()
                    .any(|u| r[0] < u[2] && u[0] < r[2] && r[1] < u[3] && u[1] < r[3])
                {
                    continue;
                }
                used.push(r);
                out.push(Prim::Text {
                    text: t.text.to_string(),
                    x: x + 2.0,
                    y: y - 2.0,
                    font: f.clone(),
                    color: css(c.fg),
                    align: TextAlign::Left,
                    baseline: TextBaseline::Alphabetic,
                });
            }
        }
        // 比例尺（左下）和「已截斷」（左上）
        let user_per_px = self.db_per_px * self.db_in_user;
        if user_per_px.is_finite() && user_per_px > 0.0 {
            let len = nice_len(user_per_px);
            let bar = len / user_per_px;
            if bar >= 8.0 && bar < w - 24.0 {
                let (x, y) = (12.0, h - 12.0);
                let label = format!("{} {}", num(len), self.unit);
                let tw = m.measure(&label, &f).width;
                // 版圖亮的地方字看不清：比例尺和它的字底下墊半透明背景（跟座標字同一種）
                out.push(Prim::Rect {
                    x: x - 4.0,
                    y: y - 9.0 - FONT_PX,
                    w: bar.max(tw) + 8.0,
                    h: FONT_PX + 15.0,
                    color: rgba(c.bg, PAD_ALPHA),
                });
                out.push(Prim::Rect {
                    x,
                    y: y - 3.0,
                    w: bar,
                    h: 2.0,
                    color: css(c.fg),
                });
                out.push(Prim::Rect {
                    x,
                    y: y - 6.0,
                    w: 1.0,
                    h: 8.0,
                    color: css(c.fg),
                });
                out.push(Prim::Rect {
                    x: x + bar - 1.0,
                    y: y - 6.0,
                    w: 1.0,
                    h: 8.0,
                    color: css(c.fg),
                });
                let tx = if tw < bar { x + 2.0 } else { x };
                out.push(Prim::Text {
                    text: label,
                    x: tx,
                    y: y - 9.0,
                    font: f.clone(),
                    color: css(c.fg),
                    align: TextAlign::Left,
                    baseline: TextBaseline::Alphabetic,
                });
            }
        }
        if self.crowded {
            out.push(Prim::Text {
                text: "放大看細節".into(),
                x: w - 8.0,
                y: NOTE_Y,
                font: f.clone(),
                color: css(c.muted),
                align: TextAlign::Right,
                baseline: TextBaseline::Alphabetic,
            });
        }
        if self.truncated {
            out.push(Prim::Text {
                text: "已截斷（檔案太大，只畫了前面一部分）".into(),
                x: 8.0,
                y: NOTE_Y,
                font: f,
                color: css(c.muted),
                align: TextAlign::Left,
                baseline: TextBaseline::Alphabetic,
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use qt_chart::render::text::FixedWidthMeasurer;

    use super::*;

    #[test]
    fn sky130_圖層名_畫圖層_通孔_標字接腳_不認得的回_none() {
        assert_eq!(sky130_name(68, 20).as_deref(), Some("met1"));
        assert_eq!(sky130_name(66, 20).as_deref(), Some("poly"));
        assert_eq!(sky130_name(67, 44).as_deref(), Some("mcon"));
        assert_eq!(sky130_name(68, 16).as_deref(), Some("met1 接腳"));
        assert_eq!(sky130_name(67, 5).as_deref(), Some("li1 標字"));
        assert_eq!(sky130_name(65, 5).as_deref(), Some("tap 標字"));
        assert_eq!(sky130_name(65, 6).as_deref(), Some("diff 標字"));
        assert_eq!(sky130_name(236, 0).as_deref(), Some("prBoundary"));
        assert_eq!(sky130_name(235, 4).as_deref(), Some("prBoundary"));
        assert_eq!(sky130_name(64, 59), None);
        assert_eq!(sky130_name(1, 0), None);
        assert_eq!(sky130_name(81, 16), None);
    }

    const C: Colors = Colors {
        bg: 0xffffff,
        fg: 0x111111,
        muted: 0x777777,
        line: 0xdddddd,
        accent: 0x884400,
    };

    fn frame<'a>(
        layers: &'a [(i16, i16)],
        visible: &'a [bool],
        points: &'a [[i32; 2]],
        polygons: &'a [Poly],
    ) -> Frame<'a> {
        Frame {
            x0: 100.0,
            y0: 200.0,
            db_per_px: 2.0,
            db_in_user: 0.001,
            unit: "µm",
            layers,
            visible,
            points,
            polygons,
            dots: &[],
            texts: &[],
            truncated: false,
            crowded: false,
        }
    }

    fn fills(ps: &[Prim]) -> Vec<&Vec<PathOp>> {
        ps.iter()
            .filter_map(|p| match p {
                Prim::Fill { path, .. } => Some(path),
                _ => None,
            })
            .collect()
    }

    // mutation：y 沒翻（y 朝上畫成朝下）、沒減視窗原點、圖層關了還畫、兩個圖層混成一條路徑 → 紅
    #[test]
    fn polygon_maps_to_pixels_and_respects_visibility() {
        let layers = [(66, 20), (67, 20)];
        let points = [
            [100, 200],
            [140, 200],
            [140, 240],
            [300, 300],
            [320, 300],
            [320, 320],
        ];
        let polys = [
            Poly {
                layer: 0,
                start: 0,
                len: 3,
            },
            Poly {
                layer: 1,
                start: 3,
                len: 3,
            },
        ];
        let f = frame(&layers, &[true, true], &points, &polys);
        let ps = f.prims(400.0, 300.0, &C, &FixedWidthMeasurer);
        let fl = fills(&ps);
        assert_eq!(fl.len(), 2, "一個圖層一條路徑");
        // 視窗左下角 (100,200) → 畫面 (0, 300)；(140,240) → (20, 280)
        assert_eq!(fl[0][0], PathOp::MoveTo(0.0, 300.0));
        assert_eq!(fl[0][2], PathOp::LineTo(20.0, 280.0));
        assert_eq!(fl[0][3], PathOp::Close);
        let f = frame(&layers, &[false, true], &points, &polys);
        assert_eq!(
            fills(&f.prims(400.0, 300.0, &C, &FixedWidthMeasurer)).len(),
            1
        );
    }

    // mutation：壞的範圍（start+len 超過 points）沒擋 → panic
    #[test]
    fn bad_ranges_are_skipped() {
        let layers = [(1, 0)];
        let points = [[0, 0], [1, 1]];
        let polys = [
            Poly {
                layer: 0,
                start: 1,
                len: 50,
            },
            Poly {
                layer: 9,
                start: 0,
                len: 2,
            },
            Poly {
                layer: 0,
                start: usize::MAX,
                len: 5,
            },
        ];
        let f = frame(&layers, &[], &points, &polys);
        assert!(fills(&f.prims(100.0, 100.0, &C, &FixedWidthMeasurer)).is_empty());
    }

    // mutation：比例尺長度不是 1／2／5、已截斷沒寫 → 紅
    #[test]
    fn scale_bar_and_truncated() {
        assert_eq!(nice_len(0.01), 1.0);
        assert_eq!(nice_len(0.025), 2.0);
        assert_eq!(nice_len(0.05), 5.0);
        let mut f = frame(&[], &[], &[], &[]);
        f.truncated = true;
        let ps = f.prims(400.0, 300.0, &C, &FixedWidthMeasurer);
        let t: Vec<_> = ps
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        // 每像素 2 db × 0.001 = 0.002 µm → 80px ≈ 0.16 → 0.2 µm
        assert!(t.contains(&"0.2 µm"), "{t:?}");
        assert!(t.iter().any(|s| s.contains("已截斷")));
    }

    // mutation：太擠時沒寫「放大看細節」、還畫外框 → 紅
    #[test]
    fn crowded_hint_and_no_outline() {
        let layers = [(1, 0)];
        let points = [[0, 0], [10, 0], [10, 10]];
        let polys = [Poly {
            layer: 0,
            start: 0,
            len: 3,
        }];
        let mut f = frame(&layers, &[], &points, &polys);
        f.crowded = true;
        let ps = f.prims(100.0, 100.0, &C, &FixedWidthMeasurer);
        assert!(ps
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text == "放大看細節")));
        assert!(!ps.iter().any(|p| matches!(p, Prim::Stroke { .. })));
        assert_eq!(fills(&ps).len(), 1);
        f.crowded = false;
        let ps = f.prims(100.0, 100.0, &C, &FixedWidthMeasurer);
        assert!(ps.iter().any(|p| matches!(p, Prim::Stroke { .. })));
    }

    // mutation：格線位置沒減視窗原點、標籤沒照使用者單位、尺規距離算成資料庫單位 → 紅
    #[test]
    fn grid_and_ruler() {
        let f = frame(&[], &[], &[], &[]);
        // x0=100 db、db_per_px=2、db_in_user=0.001 → 0.002 µm/px，80px≈0.16µm→nice 0.2µm=200db=100px
        let ps = f.grid(300.0, 200.0, &C);
        let xs: Vec<f64> = ps
            .iter()
            .filter_map(|p| match p {
                Prim::Rect { x, w: 1.0, h, .. } if *h == 200.0 => Some(*x),
                _ => None,
            })
            .collect();
        assert_eq!(
            xs,
            vec![50.0, 150.0, 250.0],
            "x=200、400、600 db → (v-100)/2 px"
        );
        let t: Vec<String> = ps
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert!(
            t.contains(&"0.2".to_string()) && t.contains(&"0.6".to_string()),
            "{t:?}"
        );
        let r = f.ruler(
            (10.0, 10.0),
            (110.0, 10.0),
            &C,
            &qt_chart::render::text::FixedWidthMeasurer,
        );
        assert!(r
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text == "0.2 µm")));
        // 距離最多三位小數（資料庫精度）：1.7 px × 0.002 = 0.0034 → 0.003 µm
        let r = f.ruler(
            (0.0, 0.0),
            (1.7, 0.0),
            &C,
            &qt_chart::render::text::FixedWidthMeasurer,
        );
        assert!(r
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text == "0.003 µm")));
        // 左下角留給比例尺：最底下的橫線不寫座標字
        let low = f.grid(300.0, 40.0, &C);
        assert!(!low
            .iter()
            .any(|p| matches!(p, Prim::Text { x, y, .. } if *x == 3.0 && *y > 40.0 - 32.0)));
        assert!(f
            .ruler(
                (5.0, 5.0),
                (5.0, 5.0),
                &C,
                &qt_chart::render::text::FixedWidthMeasurer
            )
            .is_empty());
    }

    // mutation：關掉的層沒變淡、點擊對錯行、超過上限還列 → 紅
    #[test]
    fn legend_rows_and_hit() {
        let layers = [(1, 0), (2, 0)];
        let f = frame(&layers, &[true, false], &[], &[]);
        let ps = f.legend(300.0, &C);
        let t: Vec<&str> = ps
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(t, ["1/0", "2/0"]);
        assert!(ps
            .iter()
            .any(|p| matches!(p, Prim::Rect { color, .. } if color.ends_with("0.35)"))));
        let x = 300.0 - 40.0;
        assert_eq!(f.legend_at(300.0, x, 8.0), Some(0));
        assert_eq!(f.legend_at(300.0, x, 8.0 + LEGEND_ROW), Some(1));
        assert_eq!(f.legend_at(300.0, x, 8.0 + 2.0 * LEGEND_ROW), None);
        assert_eq!(f.legend_at(300.0, 10.0, 8.0), None);
    }

    #[test]
    fn layer_colors_are_stable() {
        assert_eq!(layer_color(66, 20), layer_color(66, 20));
        assert_ne!(layer_color(66, 20), layer_color(67, 20));
        let _ = layer_color(i16::MIN, i16::MIN);
        let cs: std::collections::HashSet<u32> = (1..=6).map(|l| layer_color(l, 0)).collect();
        assert_eq!(cs.len(), 6, "相鄰的層不能同色");
    }

    #[test]
    fn overlapping_labels_keep_the_first() {
        let texts = [
            Label {
                layer: 0,
                at: [10, 10],
                text: "first",
            },
            Label {
                layer: 0,
                at: [12, 11],
                text: "covered",
            },
            Label {
                layer: 0,
                at: [200, 200],
                text: "far",
            },
            // 左右範圍重疊、上下錯開：兩個都要畫
            Label {
                layer: 0,
                at: [10, 60],
                text: "below",
            },
        ];
        let f = Frame {
            x0: 0.0,
            y0: 0.0,
            db_per_px: 1.0,
            db_in_user: 0.001,
            unit: "µm",
            layers: &[(68, 20)],
            visible: &[true],
            points: &[],
            polygons: &[],
            dots: &[],
            texts: &texts,
            truncated: false,
            crowded: false,
        };
        let got: Vec<String> = f
            .prims(400.0, 300.0, &C, &FixedWidthMeasurer)
            .into_iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        assert!(got.iter().any(|t| t == "first") && got.iter().any(|t| t == "far"));
        assert!(got.iter().any(|t| t == "below"));
        assert!(!got.iter().any(|t| t == "covered"));
    }

    /// 回傳畫出來的文字（格線座標不在 `prims` 裡）
    fn drawn(texts: &[Label]) -> Vec<String> {
        let f = Frame {
            x0: 0.0,
            y0: 0.0,
            db_per_px: 1.0,
            db_in_user: 0.001,
            unit: "µm",
            layers: &[(68, 20)],
            visible: &[true],
            points: &[],
            polygons: &[],
            dots: &[],
            texts,
            truncated: false,
            crowded: false,
        };
        f.prims(4000.0, 4000.0, &C, &FixedWidthMeasurer)
            .into_iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } if !text.ends_with("µm") => Some(text),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn side_by_side_labels_both_drawn() {
        let at = |x, text| Label {
            layer: 0,
            at: [x, 100],
            text,
        };
        // 同一列、左右分開：上下重疊也要兩個都畫
        assert_eq!(drawn(&[at(10, "aa"), at(200, "bb")]), ["aa", "bb"]);
    }

    #[test]
    fn labels_stop_at_the_limit() {
        let texts: Vec<Label> = (0..MAX_LABELS as i32 + 20)
            .map(|i| Label {
                layer: 0,
                at: [10 + (i % 20) * 100, 20 + (i / 20) * 40],
                text: "n",
            })
            .collect();
        assert_eq!(drawn(&texts).len(), MAX_LABELS);
    }

    #[test]
    fn scale_bar_has_backing() {
        let f = Frame {
            x0: 0.0,
            y0: 0.0,
            db_per_px: 100.0,
            db_in_user: 0.001,
            unit: "µm",
            layers: &[],
            visible: &[],
            points: &[],
            polygons: &[],
            dots: &[],
            texts: &[],
            truncated: false,
            crowded: false,
        };
        let ps = f.prims(400.0, 300.0, &C, &FixedWidthMeasurer);
        let (tx, ty) = ps
            .iter()
            .find_map(|p| match p {
                Prim::Text { text, x, y, .. } if text.ends_with("µm") => Some((*x, *y)),
                _ => None,
            })
            .unwrap();
        let pad = rgba(C.bg, PAD_ALPHA);
        // 墊底蓋住字，而且畫在字前面
        assert!(ps
            .iter()
            .take_while(|p| !matches!(p, Prim::Text { .. }))
            .any(|p| matches!(
                p,
                Prim::Rect { x, y, w, h, color } if *color == pad
                    && *x <= tx && tx < x + w && *y <= ty - FONT_PX && ty <= y + h
            )));
    }
}
