//! 景深圖（#1127）：一張圖＋一張深度圖（白＝近），視角偏一點時依深度挪像素，看起來有前後層次。
//! 桌面和 Android 同一份；CPU 算，不用 shader。圖檔由 App 解碼，這裡只收像素。

/// 最多挪幾成（左右照寬、上下照高）。再大，細的東西（水龍頭、窗框）旁邊會看到疊影
const SHIFT: f32 = 0.01;
/// 左右兩邊多寬以內左右的位移慢慢收到零、上下兩邊收上下的（寬高較長那邊的幾成）。
/// 要比 SHIFT 大很多：邊上才不會取到圖外、畫面不會折起來
const FADE: f32 = 0.1;
/// 深度圖先把近的往外撐、再抹平，半徑是寬高較長那邊的幾成。細的窗框、柄直接照原深度挪會裂開
const SOFT: f32 = 0.006;
/// 動多少：0 不動、FULL 全動
const FULL: i32 = 256;
/// 後端把「AI 畫的」印在右下角：在原圖上的寬、高、離右邊和下邊各多遠
const LABEL: (u32, u32, u32) = (105, 41, 16);
/// 最多同時幾條（手機的大核心大約這麼多）
const THREADS: usize = 4;
/// 一次領幾列：快慢核心、角落較慢的列都分得平均
const ROWS: usize = 16;
/// 座標用 16.16 整數算（手機上浮點除法、開根號一點一次跟不上手）
const ONE: i32 = 1 << 16;
/// 再大座標就裝不下 16.16
const MAX_SIDE: usize = 16_384;

pub struct Scene {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
    depth: Vec<u8>,
    /// 標示底下補掉之後的圖和深度：挪像素用這兩份
    under: Vec<u8>,
    under_depth: Vec<u8>,
    /// 原地蓋回去的那塊（左、上、右、下）
    label: Option<[usize; 4]>,
    /// 每一欄左右動多少、每一列上下動多少（0～FULL）。分開算，直線、橫線才不會彎
    cols: Vec<u16>,
    rows: Vec<u16>,
}

impl Scene {
    /// rgba 一點 4 bytes、depth 一點 1 byte，兩張同尺寸；大小不合是 None
    pub fn new(width: u32, height: u32, rgba: Vec<u8>, depth: Vec<u8>) -> Option<Scene> {
        let (width, height) = (width as usize, height as usize);
        if width > MAX_SIDE || height > MAX_SIDE {
            return None;
        }
        let n = width.checked_mul(height).filter(|n| *n > 0)?;
        if rgba.len() != n.checked_mul(4)? || depth.len() != n {
            return None;
        }
        let long = width.max(height) as f32;
        let depth = soften(&depth, width, (long * SOFT).round() as usize);
        let weights = |side: usize| -> Vec<u16> {
            (0..side)
                .map(|at| {
                    let t = (at.min(side - 1 - at) as f32 / (long * FADE)).min(1.0);
                    (t * t * (3.0 - 2.0 * t) * FULL as f32) as u16
                })
                .collect()
        };
        Some(Scene {
            width,
            height,
            under: rgba.clone(),
            under_depth: depth.clone(),
            rgba,
            depth,
            label: None,
            cols: weights(width),
            rows: weights(height),
        })
    }

    /// 留住後端印的「AI 畫的」。full 是原圖多寬：這張縮過，標示也跟著縮，四邊各多留一點
    /// （縮圖會讓邊上暈開，尺寸也不是整數）
    pub fn keep_label(&mut self, full: u32) {
        let (w, h, margin) = LABEL;
        let now = self.width as u32;
        if full <= now {
            return self.keep(w, h, margin);
        }
        let near = (margin * now / full).saturating_sub(1);
        let far = |n: u32| ((n + margin) * now).div_ceil(full) + 1;
        self.keep(far(w) - near, far(h) - near, near);
    }

    /// 右下角的標示：寬、高、離右邊和下邊各多遠，照這張圖的點算。挪像素時當它不存在（底下用兩旁補滿），最後原樣蓋回原位。
    fn keep(&mut self, width: u32, height: u32, margin: u32) {
        let (w, h) = (self.width, self.height);
        let span = |all: usize, size: u32| {
            let end = all.saturating_sub(margin as usize);
            (end.saturating_sub(size as usize), end)
        };
        let ((left, right), (top, bottom)) = (span(w, width), span(h, height));
        self.label = (left < right && top < bottom).then_some([left, top, right, bottom]);
        self.under.copy_from_slice(&self.rgba);
        self.under_depth.copy_from_slice(&self.depth);
        let Some(label) = self.label else { return };
        fill(&mut self.under, w, 4, label);
        // 深度圖上標示的影響會往外暈（撐寬、抹平），多補一圈
        let pad = 2 * (w.max(h) as f32 * SOFT).round() as usize;
        let wider = [
            left.saturating_sub(pad),
            top.saturating_sub(pad),
            (right + pad).min(w),
            (bottom + pad).min(h),
        ];
        fill(&mut self.under_depth, w, 1, wider);
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width as u32, self.height as u32)
    }

    /// 視角偏移 tilt（各 -1～1：手機的傾斜、電腦的滑鼠）畫一張到 out（同尺寸 RGBA）。
    /// 0,0 就是原圖。橫切成幾條一起算（手機單一核心畫大圖跟不上）。
    pub fn render(&self, tilt_x: f32, tilt_y: f32, out: &mut [u8]) {
        assert_eq!(out.len(), self.rgba.len());
        // NaN（感測器壞值）當沒偏
        let reach = |t: f32| if t.is_nan() { 0.0 } else { t.clamp(-1.0, 1.0) };
        // 深度 0～255 對到 -0.5～0.5，乘 2 倍幅度：最近和最遠各挪 SHIFT。每個深度值挪多少先算好
        let shifts = |t: f32, side: usize| -> [i32; 256] {
            let most = reach(t) * side as f32 * SHIFT * 2.0 * ONE as f32;
            std::array::from_fn(|d| (most * (d as f32 / 255.0 - 0.5)).round() as i32)
        };
        let (sx, sy) = (shifts(tilt_x, self.width), shifts(tilt_y, self.height));
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(THREADS));
        let jobs = std::sync::Mutex::new(out.chunks_mut(ROWS * self.width * 4).enumerate());
        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| loop {
                    // 鎖只在領工作時拿著
                    let job = jobs.lock().unwrap_or_else(|e| e.into_inner()).next();
                    let Some((i, chunk)) = job else { break };
                    for (j, row) in chunk.chunks_mut(self.width * 4).enumerate() {
                        self.row(i * ROWS + j, &sx, &sy, row);
                    }
                });
            }
        });
        if let Some([left, top, right, bottom]) = self.label {
            for y in top..bottom {
                let at = (y * self.width + left) * 4..(y * self.width + right) * 4;
                out[at.clone()].copy_from_slice(&self.rgba[at]);
            }
        }
    }

    /// 畫第 y 列
    fn row(&self, y: usize, sx: &[i32; 256], sy: &[i32; 256], out: &mut [u8]) {
        let by = y as i32 * ONE;
        // 先除再乘：很大的圖也裝得下 i32
        let part = |s: i32, m: u16| (s / FULL) * i32::from(m);
        let down = self.rows[y];
        for ((x, px), &across) in out
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .enumerate()
            .zip(&self.cols)
        {
            *px = self.pixel(x as i32 * ONE, by, |d| {
                (part(sx[d], across), part(sy[d], down))
            });
        }
    }

    /// 反向取樣：這個輸出點看到的是原圖哪裡，照那裡的深度（shift 給要挪多少）逼近幾次
    #[inline(always)]
    fn pixel(&self, bx: i32, by: i32, shift: impl Fn(usize) -> (i32, i32)) -> [u8; 4] {
        let w = self.width;
        let (mx, my) = ((w - 1) as i32 * ONE, (self.height - 1) as i32 * ONE);
        let (mut x, mut y) = (bx, by);
        for _ in 0..3 {
            let near = |s: i32, most: i32| ((s.clamp(0, most) + ONE / 2) >> 16) as usize;
            let (dx, dy) = shift(usize::from(self.under_depth[near(y, my) * w + near(x, mx)]));
            (x, y) = (bx + dx, by + dy);
        }
        let (x, y) = (x.clamp(0, mx), y.clamp(0, my));
        let (x0, y0) = ((x >> 16) as usize, (y >> 16) as usize);
        let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(self.height - 1));
        let (fx, fy) = ((x >> 8) as u32 & 255, (y >> 8) as u32 & 255);
        let p = |x: usize, y: usize| {
            let at = (y * w + x) * 4;
            u32::from_le_bytes(self.under[at..at + 4].try_into().unwrap())
        };
        // 一次混兩個色版：每個色版佔 16 位元
        const LANES: u32 = 0x00ff_00ff;
        let mix = |a: u32, b: u32, f: u32| ((a * (256 - f) + b * f + 0x0080_0080) >> 8) & LANES;
        let (a, b, c, d) = (p(x0, y0), p(x1, y0), p(x0, y1), p(x1, y1));
        let half = |shift: u32| {
            let lane = |v: u32| (v >> shift) & LANES;
            mix(mix(lane(a), lane(b), fx), mix(lane(c), lane(d), fx), fy)
        };
        (half(0) | (half(8) << 8)).to_le_bytes()
    }
}

/// 把這塊（左、上、右、下）每一列照左右緊鄰的兩點漸層補滿：橫的線接得起來。一邊沒有就照另一邊
fn fill(data: &mut [u8], width: usize, channels: usize, [left, top, right, bottom]: [usize; 4]) {
    for row in data.chunks_mut(width * channels).take(bottom).skip(top) {
        let before = left.checked_sub(1);
        let after = (right < width).then_some(right);
        let Some((a, b)) = before.or(after).zip(after.or(before)) else {
            return;
        };
        let span = (right - left + 1) as u32;
        for x in left..right {
            let f = (x - left + 1) as u32;
            for c in 0..channels {
                let from = u32::from(row[a * channels + c]);
                let to = u32::from(row[b * channels + c]);
                row[x * channels + c] = ((from * (span - f) + to * f + span / 2) / span) as u8;
            }
        }
    }
}

/// 半徑 r 內取最大（近的撐出去），再取平均。橫一遍、直一遍，整列整列算
fn soften(depth: &[u8], width: usize, r: usize) -> Vec<u8> {
    let max = |from: &mut dyn Iterator<Item = u8>| from.max().unwrap_or(0);
    let mean = |from: &mut dyn Iterator<Item = u8>| {
        let (sum, n) = from.fold((0u32, 0u32), |(s, n), v| (s + u32::from(v), n + 1));
        (sum / n.max(1)) as u8
    };
    let height = depth.len() / width;
    let pass = |src: &[u8], pick: &dyn Fn(&mut dyn Iterator<Item = u8>) -> u8| {
        let across: Vec<u8> = src
            .chunks(width)
            .flat_map(|row| {
                (0..width).map(|x| {
                    let near = &row[x.saturating_sub(r)..=(x + r).min(width - 1)];
                    pick(&mut near.iter().copied())
                })
            })
            .collect();
        (0..depth.len())
            .map(|i| {
                let (x, y) = (i % width, i / width);
                let rows = y.saturating_sub(r)..=(y + r).min(height - 1);
                pick(&mut rows.map(|y| across[y * width + x]))
            })
            .collect::<Vec<u8>>()
    };
    pass(&pass(depth, &max), &mean)
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 200;
    const H: usize = 100;

    /// 紅色＝原本的 x：畫出來的紅色就知道取樣自哪一欄
    fn ramp(depth: u8) -> Scene {
        let rgba = (0..W * H)
            .flat_map(|i| [(i % W) as u8, 0, 0, 255])
            .collect();
        Scene::new(W as u32, H as u32, rgba, vec![depth; W * H]).unwrap()
    }

    fn row(s: &Scene, x: f32) -> Vec<u8> {
        let mut out = vec![0; W * H * 4];
        s.render(x, 0.0, &mut out);
        (0..W).map(|i| out[(H / 2 * W + i) * 4]).collect()
    }

    #[test]
    fn 近的和遠的往反方向挪_最多挪寬度的百分之一() {
        let (near, far) = (ramp(255), ramp(0));
        let still = row(&near, 0.0)[W / 2] as i32;
        assert_eq!(row(&near, 1.0)[W / 2] as i32 - still, 2);
        assert_eq!(row(&far, 1.0)[W / 2] as i32 - still, -2);
        assert_eq!(row(&near, 7.0), row(&near, 1.0));
        assert_eq!(row(&near, f32::NAN), row(&near, 0.0));
    }

    #[test]
    fn 沒偏就是原圖_挪到底不露空也不折() {
        let rgba = (0..W * H)
            .flat_map(|i| [(i % W) as u8, (i / W) as u8, 0, 255])
            .collect::<Vec<u8>>();
        for depth in [0, 255] {
            let s = Scene::new(W as u32, H as u32, rgba.clone(), vec![depth; W * H]).unwrap();
            let mut out = vec![0; W * H * 4];
            s.render(0.0, 0.0, &mut out);
            assert_eq!(out, rgba);
            for tilt in [-1.0, 1.0] {
                s.render(tilt, tilt, &mut out);
                let at = |x: usize, y: usize, c: usize| out[(y * W + x) * 4 + c];
                for y in 0..H {
                    for x in 0..W {
                        // 左右兩邊不往左右挪、上下兩邊不往上下挪
                        if x == 0 || x == W - 1 {
                            assert_eq!(at(x, y, 0), x as u8, "{x},{y}");
                        }
                        if y == 0 || y == H - 1 {
                            assert_eq!(at(x, y, 1), y as u8, "{x},{y}");
                        }
                        // 取樣位置照順序往右、往下：沒有折起來，也沒被夾在邊上
                        assert!(x == 0 || at(x, y, 0) >= at(x - 1, y, 0), "{x},{y}");
                        assert!(y == 0 || at(x, y, 1) >= at(x, y - 1, 1), "{x},{y}");
                    }
                }
            }
        }
    }

    #[test]
    fn 上下也照深度挪_分條算接得起來() {
        // 綠＝y；高 101 分不整除，每一列都要接著上一列
        let (w, h) = (60, 101);
        let rgba = (0..w * h)
            .flat_map(|i| [0, (i / w) as u8, 0, 255])
            .collect::<Vec<u8>>();
        let column = |depth: u8, tilt: f32| {
            let s = Scene::new(w as u32, h as u32, rgba.clone(), vec![depth; w * h]).unwrap();
            let mut out = vec![0; w * h * 4];
            s.render(0.0, tilt, &mut out);
            (0..h)
                .map(|y| out[(y * w + w / 2) * 4 + 1] as i32)
                .collect::<Vec<_>>()
        };
        let still = column(255, 0.0);
        assert!(column(255, 1.0)[h / 2] > still[h / 2]);
        assert!(column(0, 1.0)[h / 2] < still[h / 2]);
        assert!(column(255, 1.0)
            .windows(2)
            .all(|p| p[1] >= p[0] && p[1] - p[0] <= 2));
    }

    #[test]
    fn 標示原地不動_外面沒有第二份_旁邊的橫線不彎() {
        // 照後端的版面：1216×832、標示 105×41、離右下各 16
        let (w, h) = (1216usize, 832usize);
        let label =
            |x: usize, y: usize| (w - 121..w - 16).contains(&x) && (h - 57..h - 16).contains(&y);
        // 紅綠是橫線圖（只跟 y 有關），藍只有標示有
        let rgba = (0..w * h)
            .flat_map(|i| {
                let (x, y) = (i % w, i / w);
                let line = if (y / 6).is_multiple_of(2) { 200 } else { 40 };
                [line, line, if label(x, y) { 255 } else { 0 }, 255]
            })
            .collect::<Vec<u8>>();
        for depth in [0, 255] {
            let mut s = Scene::new(w as u32, h as u32, rgba.clone(), vec![depth; w * h]).unwrap();
            s.keep(105, 41, 16);
            let mut out = vec![0; w * h * 4];
            s.render(0.0, 0.0, &mut out);
            assert_eq!(out, rgba);
            for (tx, ty) in [(1.0, 1.0), (-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0)] {
                s.render(tx, ty, &mut out);
                for y in 0..h {
                    for x in 0..w {
                        let at = (y * w + x) * 4;
                        if label(x, y) {
                            assert_eq!(out[at..at + 4], rgba[at..at + 4], "{x},{y}");
                        } else {
                            assert_eq!(out[at + 2], 0, "重影 {x},{y} 偏 {tx},{ty}");
                            assert_eq!(out[at], out[y * w * 4], "橫線彎了 {x},{y}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn 圖縮過_標示外面也沒有第二份() {
        // 手機把圖縮到寬 720（雙線性）。標示塗藍、其他全黑：偏了之後，標示外面不能多出藍點
        let (fw, fh) = (1024usize, 768usize);
        let blue = |x: usize, y: usize| {
            let on = (fw - 121..fw - 16).contains(&x) && (fh - 57..fh - 16).contains(&y);
            if on {
                255.0
            } else {
                0.0
            }
        };
        for w in [720usize, 700, 641, 512] {
            let h = fh * w / fw;
            let at = |i: usize, small: usize, full: usize| {
                let p = ((i as f64 + 0.5) * full as f64 / small as f64 - 0.5).max(0.0);
                (p as usize, (p as usize + 1).min(full - 1), p.fract())
            };
            let rgba = (0..w * h)
                .flat_map(|i| {
                    let ((x0, x1, fx), (y0, y1, fy)) = (at(i % w, w, fw), at(i / w, h, fh));
                    let row = |y| blue(x0, y) * (1.0 - fx) + blue(x1, y) * fx;
                    [
                        0,
                        0,
                        (row(y0) * (1.0 - fy) + row(y1) * fy).round() as u8,
                        255,
                    ]
                })
                .collect::<Vec<u8>>();
            for depth in [0, 255] {
                let deep = vec![depth; w * h];
                let mut s = Scene::new(w as u32, h as u32, rgba.clone(), deep).unwrap();
                s.keep_label(fw as u32);
                let mut out = vec![0; w * h * 4];
                for (tx, ty) in [(1.0, 1.0), (-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0)] {
                    s.render(tx, ty, &mut out);
                    assert!(out == rgba, "寬 {w} 深 {depth} 偏 {tx},{ty}");
                }
            }
        }
    }

    #[test]
    fn 標示比圖大或貼邊也不當掉() {
        let mut s = Scene::new(4, 3, vec![9; 48], vec![5; 12]).unwrap();
        let mut out = vec![0; 48];
        for (w, h, margin) in [(100, 100, 0), (2, 2, 0), (2, 2, 50), (0, 2, 1)] {
            s.keep(w, h, margin);
            s.render(1.0, 1.0, &mut out);
            assert_eq!(out, vec![9; 48]);
        }
    }

    #[test]
    fn 深度圖的細線撐寬抹平_平的不變() {
        let line: Vec<u8> = (0..9 * 3)
            .map(|i| if i % 9 == 4 { 200 } else { 0 })
            .collect();
        assert_eq!(
            soften(&line, 9, 2)[9..18],
            [66, 100, 120, 160, 200, 160, 120, 100, 66]
        );
        assert_eq!(soften(&[7; 12], 4, 3), [7; 12]);
        assert_eq!(soften(&line, 9, 0), line);
    }

    #[test]
    fn 尺寸不合不收() {
        assert!(Scene::new(2, 2, vec![0; 16], vec![0; 3]).is_none());
        assert!(Scene::new(2, 2, vec![0; 12], vec![0; 4]).is_none());
        assert!(Scene::new(0, 2, vec![], vec![]).is_none());
        assert!(Scene::new(20_000, 1, vec![0; 80_000], vec![0; 20_000]).is_none());
    }
}
