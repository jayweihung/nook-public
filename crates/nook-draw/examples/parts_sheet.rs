//! 零件立體圖的總表（#1452、#1497）：用 App 畫立體道具的同一套畫做好的零件（一排四個），深淺色各一張，並核對「畫出來的」
//! 和「點到的」是同一個部位、印畫一幀的 p50／p95。`cargo run --release -p nook-draw --example parts_sheet -- <輸出資料夾>`
//! 上半：打開時的樣子（電阻是 1 kΩ 的棕黑紅金）；下半：轉一個角度，LED 亮著。
use std::time::Instant;

use common_avatar::{prop, render::Offscreen};
use nook_draw::parts::{named, Part, BUILTIN};

const SIDE: u32 = 480;
const VIEW: [[f32; 2]; 2] = [[0.6, 0.35], [-0.9, 0.55]];

fn draw(part: &Part, view: [f32; 2]) -> (Vec<u8>, f64) {
    let mut gpu = Offscreen::new(&part.model, SIDE, SIDE).expect("GPU 起不來");
    let frame = prop::frame(view[0], view[1]);
    let mut ms: Vec<f64> = (0..60)
        .map(|_| {
            let t = Instant::now();
            gpu.draw(&part.model, &frame);
            t.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    ms.sort_by(f64::total_cmp);
    println!(
        "  畫一幀 {SIDE}×{SIDE}：60 次 p50 {:.2}ms p95 {:.2}ms（{}）",
        ms[30], ms[56], gpu.gpu.name
    );
    (gpu.draw(&part.model, &frame).0, ms[30])
}

/// 一個部位塗成洋紅畫出來，那些像素點下去是不是它；回 (點對的, 全部)
fn check(glb: &[u8], name: &str, view: [f32; 2]) -> (usize, usize) {
    let mut p = Part::load(glb).expect("讀不了");
    for m in &mut p.model.materials {
        m.outline_width = 0.0;
    }
    p.paint(name, "#ff00ff");
    let (px, _) = draw(&p, view);
    let (mut good, mut all) = (0, 0);
    for y in (2..SIDE - 2).step_by(3) {
        for x in (2..SIDE - 2).step_by(3) {
            // 邊緣那幾個像素不算：四周都是洋紅才算
            let magenta = |x: u32, y: u32| {
                let c = &px[((y * SIDE + x) * 4) as usize..][..4];
                c[3] == 255 && c[1] < 20 && c[0] > 60 && c[2] > 60
            };
            if magenta(x, y)
                && magenta(x - 2, y)
                && magenta(x + 2, y)
                && magenta(x, y - 2)
                && magenta(x, y + 2)
            {
                all += 1;
                let at = |v: u32| (v as f32 + 0.5) / SIDE as f32;
                good += usize::from(p.pick(at(x), at(y), view[0], view[1]) == Some(name));
            }
        }
    }
    (good, all)
}

fn main() {
    let out = std::env::args().nth(1).expect("要給輸出資料夾");
    let lines = BUILTIN.len().div_ceil(4) as u32;
    let (w, h) = (SIDE * 4 + 100, (SIDE + 20) * lines * 2 + 20);
    let paper: [u32; 3] = [0xf3, 0xf0, 0xe8];
    let mut tiles = vec![];
    for (row, view) in VIEW.into_iter().enumerate() {
        for (col, (name, glb, parts)) in BUILTIN.into_iter().enumerate() {
            let mut p = Part::load(glb).expect("讀不了");
            for (i, c) in ["brown", "black", "red", "gold"].iter().enumerate() {
                if let Some(hex) = named("bands", c) {
                    p.paint(&format!("band{}", i + 1), &hex);
                }
            }
            if row == 1 {
                p.glow("lens");
            }
            println!("{name}");
            let cell = (col % 4, row as u32 * lines + col as u32 / 4);
            tiles.push((cell.0 as u32, cell.1, draw(&p, view).0));
            if row == 0 {
                for part in parts {
                    let (good, all) = check(glb, part, view);
                    println!("  點 {part}：{good}/{all}");
                }
            }
        }
    }
    for (file, page) in [
        ("parts-light.png", [0xffu8, 0xff, 0xff]),
        ("parts-dark.png", [0x15, 0x17, 0x1c]),
    ] {
        let mut img =
            image::RgbaImage::from_pixel(w, h, image::Rgba([page[0], page[1], page[2], 255]));
        for (col, row, px) in &tiles {
            let (left, top) = (20 + col * (SIDE + 20), 20 + row * (SIDE + 20));
            for y in 0..SIDE {
                for x in 0..SIDE {
                    let c = &px[((y * SIDE + x) * 4) as usize..][..4];
                    let rest = 255 - u32::from(c[3]);
                    // 讀回的是預乘 alpha
                    let ch =
                        |i: usize| (u32::from(c[i]) + (paper[i] * rest + 127) / 255).min(255) as u8;
                    img.put_pixel(left + x, top + y, image::Rgba([ch(0), ch(1), ch(2), 255]));
                }
            }
        }
        img.save(format!("{out}/{file}")).expect("存不了");
    }
}
