//! 版圖的圖層先在背景畫成一張圖，畫面每一幀只貼圖（#854）。
//! 整顆晶片的視窗有二十萬個多邊形，每一幀重做路徑會卡一秒多；標籤、比例尺、格線不多，仍由 `Frame::marks`、`grid` 每一幀畫。
use tiny_skia::{Color, FillRule, Paint, Path, PathBuilder, PixmapMut, Rect, Stroke, Transform};

use crate::gds::{layer_color, Frame};

/// 填色、外框的不透明度
const FILL_A: f32 = 0.4;
const LINE_A: f32 = 0.95;
/// 點的邊長（CSS 像素）
const DOT: f32 = 1.5;
/// 頂點離畫面多遠就夾住（圖的像素）：再遠 tiny-skia 的整數座標會溢位、整層不畫。
/// shortcut: 直的橫的邊夾住不變形；一百萬像素以外的斜邊會歪一點，真的看得出來再改成照視窗裁
const FAR: f64 = 1e6;

/// 畫好的圖：BGRA（gpui 要的順序）、底色不透明
pub struct Image {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}

impl Frame<'_> {
    /// 圖層（編號小的在下）和點畫成 `w`×`h` CSS 像素的圖；`scale` 是一個 CSS 像素幾個圖的像素。
    /// 切成幾條橫的同時畫；大小是 0 或大到放不下就回 None
    pub fn image(&self, w: f64, h: f64, scale: f64, bg: u32) -> Option<Image> {
        let size = |v: f64| Some((v * scale).round()).filter(|v| (1.0..=16384.0).contains(v));
        let (iw, ih) = (size(w)? as u32, size(h)? as u32);
        let mut bgra = vec![0; iw as usize * ih as usize * 4];
        let at = |p: [i32; 2]| {
            let (x, y) = self.px(h, p);
            let far = |v: f64| (v * scale).clamp(-FAR, FAR) as f32;
            (far(x), far(y))
        };

        let mut paths: Vec<PathBuilder> = vec![PathBuilder::new(); self.layers.len()];
        for p in self.polygons.iter().filter(|p| self.on(p.layer)) {
            let (Some(pts @ [first, ..]), Some(path)) = (
                self.points.get(p.start..p.start.saturating_add(p.len)),
                paths.get_mut(p.layer),
            ) else {
                continue;
            };
            // 鏡像放置的元件點序是反的：統一成同一個方向，同一層重疊的地方才是聯集，不會互相抵消挖空
            let back = clockwise(pts);
            let (x, y) = at(*first);
            path.move_to(x, y);
            for i in 1..pts.len() {
                let (x, y) = at(pts[if back { pts.len() - i } else { i }]);
                path.line_to(x, y);
            }
            path.close();
        }
        // 太擠時不畫外框：全是框線反而看不清，也省一半
        let outline = (!self.crowded).then(|| Stroke {
            width: scale as f32,
            ..Stroke::default()
        });
        let shapes: Vec<(Path, usize)> = (paths.into_iter().enumerate())
            .filter_map(|(i, p)| Some((p.finish()?, i)))
            .collect();
        let dots: Vec<(f32, f32, usize)> = (self.dots.iter())
            .filter(|d| self.on(d.layer) && d.layer < self.layers.len())
            .map(|d| {
                let (x, y) = at(d.at);
                (x, y, d.layer)
            })
            .collect();
        let paint = |layer: usize, a: f32| {
            let (l, d) = self.layers[layer];
            let mut p = Paint::default();
            p.set_color(bgr(layer_color(l, d), a));
            p
        };
        let dot_paints: Vec<Paint> = (0..self.layers.len())
            .map(|i| Paint {
                // 點只有一兩個像素：對齊像素畫，省一半時間
                anti_alias: false,
                ..paint(i, LINE_A)
            })
            .collect();

        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        let rows = (ih as usize).div_ceil((cores / 2).clamp(1, 8));
        let (shapes, dots, dot_paints, outline, paint) =
            (&shapes, &dots, &dot_paints, &outline, &paint);
        std::thread::scope(|s| {
            for (n, band) in bgra.chunks_mut(rows * iw as usize * 4).enumerate() {
                s.spawn(move || {
                    let bh = (band.len() / (iw as usize * 4)) as u32;
                    let Some(mut m) = PixmapMut::from_bytes(band, iw, bh) else {
                        return;
                    };
                    let top = (n * rows) as f32;
                    let t = Transform::from_translate(0.0, -top);
                    m.fill(bgr(bg, 1.0));
                    for (path, layer) in shapes {
                        m.fill_path(path, &paint(*layer, FILL_A), FillRule::Winding, t, None);
                        if let Some(line) = outline {
                            m.stroke_path(path, &paint(*layer, LINE_A), line, t, None);
                        }
                    }
                    // 自己取整：tiny-skia 把 1.5 收成 1，點會變小
                    let side = (DOT * scale as f32).round().max(1.0);
                    for (x, y, layer) in dots {
                        // 先取整再減 top：每一條取整的結果才一樣
                        let (x, y) = ((x - side / 2.0).round(), (y - side / 2.0).round() - top);
                        if y > bh as f32 || y + side < 0.0 {
                            continue;
                        }
                        if let Some(r) = Rect::from_xywh(x, y, side, side) {
                            m.fill_rect(r, &dot_paints[*layer], Transform::identity(), None);
                        }
                    }
                });
            }
        });
        Some(Image { w: iw, h: ih, bgra })
    }
}

/// 點序是不是順時針（y 朝上，有號面積是負的）；從第一點算起，座標很大時也不失準
fn clockwise(pts: &[[i32; 2]]) -> bool {
    let d = |p: [i32; 2], i: usize| f64::from(p[i]) - f64::from(pts[0][i]);
    let area: f64 = (pts.windows(2))
        .map(|w| d(w[0], 0) * d(w[1], 1) - d(w[1], 0) * d(w[0], 1))
        .sum();
    area < 0.0
}

/// 紅藍對調的顏色：畫出來的位元組就是 BGRA，不用再整張換一次
fn bgr(c: u32, a: f32) -> Color {
    let v = |s: u32| ((c >> s) & 0xff) as f32 / 255.0;
    Color::from_rgba(v(0), v(8), v(16), a).unwrap_or(Color::BLACK)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gds::{Dot, Poly};

    const BG: u32 = 0x102030;

    fn frame<'a>(points: &'a [[i32; 2]], polygons: &'a [Poly], dots: &'a [Dot]) -> Frame<'a> {
        Frame {
            x0: 100.0,
            y0: 200.0,
            db_per_px: 2.0,
            db_in_user: 0.001,
            unit: "µm",
            layers: &[(66, 20), (67, 20)],
            visible: &[true, true],
            points,
            polygons,
            dots,
            texts: &[],
            truncated: false,
            crowded: true,
        }
    }

    fn at(i: &Image, x: u32, y: u32) -> [u8; 4] {
        let p = ((y * i.w + x) * 4) as usize;
        i.bgra[p..p + 4].try_into().unwrap()
    }

    const BG_PX: [u8; 4] = [0x30, 0x20, 0x10, 255];

    fn square(layer: usize, start: usize) -> Poly {
        Poly {
            layer,
            start,
            len: 4,
        }
    }

    // mutation：y 沒翻、沒減視窗原點、沒乘 scale、紅藍沒對調、圖層關了還畫、每條橫的沒往上移 → 紅
    #[test]
    fn 多邊形畫在對的像素_倍率_顏色_開關() {
        // 視窗左下角 (100,200)、一像素 2 db：這塊是畫面 x 10..30、y（朝下，高 100）60..80
        let pts = [[120, 240], [160, 240], [160, 280], [120, 280]];
        let polys = [square(0, 0)];
        let mut f = frame(&pts, &polys, &[]);
        let [_, r, g, b] = layer_color(66, 20).to_be_bytes();
        let mix = |c: u8, bg: u8| (f32::from(c) * 0.4 + f32::from(bg) * 0.6).round() as i32;
        let want = [mix(b, 0x30), mix(g, 0x20), mix(r, 0x10)];
        for k in [1, 2] {
            let i = f.image(50.0, 100.0, f64::from(k), BG).unwrap();
            assert_eq!((i.w, i.h), (50 * k, 100 * k));
            for (x, y) in [(11, 61), (28, 78), (20, 70)] {
                let p = at(&i, x * k, y * k);
                for c in 0..3 {
                    assert!((i32::from(p[c]) - want[c]).abs() <= 1, "{p:?} {want:?}");
                }
                assert_eq!(p[3], 255, "底色不透明");
            }
            for (x, y) in [(8, 70), (32, 70), (20, 58), (20, 82), (20, 30)] {
                assert_eq!(at(&i, x * k, y * k), BG_PX, "{x},{y}");
            }
        }
        f.visible = &[false, true];
        let i = f.image(50.0, 100.0, 1.0, BG).unwrap();
        assert_eq!(at(&i, 20, 70), BG_PX);
    }

    // mutation：點序沒統一（鏡像放置的元件是反的）→ 重疊處被挖空，紅
    #[test]
    fn 點序相反的兩塊重疊_不挖空() {
        // 三塊：正的、往右上錯開的反的、跟第一塊完全重疊的反的
        let pts = [
            [120, 240],
            [160, 240],
            [160, 280],
            [120, 280],
            [140, 260],
            [140, 300],
            [180, 300],
            [180, 260],
            [120, 240],
            [120, 280],
            [160, 280],
            [160, 240],
        ];
        let one = [square(0, 0)];
        let i = frame(&pts, &one, &[]).image(50.0, 100.0, 1.0, BG).unwrap();
        let want = at(&i, 15, 75);
        assert_ne!(want, BG_PX);
        for polys in [
            vec![square(0, 0), square(0, 4)],
            vec![square(0, 4), square(0, 0)],
            vec![square(0, 0), square(0, 8)],
            vec![square(0, 0), square(0, 4), square(0, 8)],
        ] {
            let i = frame(&pts, &polys, &[])
                .image(50.0, 100.0, 1.0, BG)
                .unwrap();
            // 畫面 (25, 65) 在第一塊和第二塊重疊的地方
            for (x, y) in [(15, 75), (25, 65)] {
                assert_eq!(at(&i, x, y), want, "{polys:?} {x},{y}");
            }
        }
    }

    // mutation：倒著走時少走一個頂點、起點算錯 → 紅
    #[test]
    fn 反向的_l_形跟正向一樣() {
        let l = [
            [120, 240],
            [180, 240],
            [180, 260],
            [140, 260],
            [140, 300],
            [120, 300],
        ];
        let one = [Poly {
            len: 6,
            ..square(0, 0)
        }];
        let draw = |pts: &[[i32; 2]]| {
            frame(pts, &one, &[])
                .image(50.0, 100.0, 1.0, BG)
                .unwrap()
                .bgra
        };
        let want = draw(&l);
        let mut back = l;
        back.reverse();
        for _ in 0..6 {
            back.rotate_left(1);
            assert_eq!(draw(&back), want, "{back:?}");
        }
    }

    // mutation：太擠時還畫外框、不擠時沒畫 → 紅
    #[test]
    fn 外框只在不擠時畫_點照圖層色() {
        let pts = [[120, 240], [160, 240], [160, 280], [120, 280]];
        let polys = [square(0, 0)];
        let dots = [Dot {
            layer: 1,
            at: [180, 380],
        }];
        let mut f = frame(&pts, &polys, &dots);
        let i = f.image(50.0, 100.0, 1.0, BG).unwrap();
        assert_eq!(at(&i, 10, 70), at(&i, 20, 70), "邊上跟裡面一樣");
        // 點在畫面 (40, 10)
        assert_ne!(at(&i, 40, 10), BG_PX);
        assert_eq!(at(&i, 43, 10), BG_PX);
        f.crowded = false;
        let i = f.image(50.0, 100.0, 1.0, BG).unwrap();
        assert_ne!(at(&i, 10, 70), at(&i, 20, 70), "邊上有外框");
    }

    // mutation：頂點沒夾住 → 放很大時整層不見
    #[test]
    fn 放到最大還畫得到() {
        const M: i32 = 1_500_000_000;
        let pts = [[-M, -M], [M, -M], [M, M], [-M, M]];
        let polys = [square(0, 0)];
        let mut f = frame(&pts, &polys, &[]);
        f.db_per_px = 0.001;
        f.crowded = false;
        let i = f.image(50.0, 100.0, 2.0, BG).unwrap();
        assert_ne!(at(&i, 50, 100), BG_PX);
    }

    // mutation：壞的範圍、沒有的圖層沒擋 → panic
    #[test]
    fn 壞的範圍_大小零_不當掉() {
        let pts = [[0, 0], [1, 1]];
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
            Poly {
                layer: 0,
                start: 0,
                len: 0,
            },
        ];
        let dots = [Dot {
            layer: 9,
            at: [120, 240],
        }];
        let f = frame(&pts, &polys, &dots);
        let i = f.image(20.0, 20.0, 1.0, BG).unwrap();
        assert!(i.bgra.as_chunks::<4>().0.iter().all(|p| *p == BG_PX));
        assert!(f.image(0.0, 20.0, 1.0, BG).is_none());
        assert!(f.image(20.0, 1e6, 1.0, BG).is_none());
        assert!(f.image(f64::NAN, 20.0, 1.0, BG).is_none());
    }
}
