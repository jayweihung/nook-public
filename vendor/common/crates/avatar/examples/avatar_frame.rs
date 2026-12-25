//! 畫 Natasha 量效能：`cargo run --release -p common-avatar --example avatar_frame -- <模型.vrm> [輸出.png] [幀數] [left|point]`（left：內容在左邊，閒著時轉過去看；point：指著左邊的內容）
//! 前一半閒著、後一半講話（音量用正弦波假裝），印每一段的 p50／p95 和用的 GPU，
//! 存閒著最後一幀（<輸出>-idle.png）和講話最後一幀的 PNG。
//! 第 5 個參數給語氣（happy…thinking）就用那個語氣；另存 <輸出>-mood.png：講話中、嘴閉著、語氣開始 0.3 秒後。
//! 第 6 個參數給幀率（例如 7）：照那個步長把九種語氣和平常臉各念 1.5 秒，存每次換語氣後的前 4 幀
//! （<輸出>-seq-<第幾種>-<第幾幀>.png），看換語氣時頭髮和頭頂。
//! 模型不放進 repo（授權不可再散佈），從後端下載的或本機的路徑給它。
use std::time::Instant;

use common_avatar::{render::Offscreen, Avatar, AvatarInput, AvatarState, Mood, Side};

fn pct(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(f64::total_cmp);
    v[((v.len() - 1) as f64 * p).round() as usize]
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = args.get(1).expect("要給模型檔路徑");
    let out = args.get(2).cloned().unwrap_or_else(|| "natasha.png".into());
    let n: usize = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(600);
    let look_at = args.get(4).filter(|s| *s == "left").map(|_| Side::Left);
    let pointing = args.get(4).is_some_and(|s| s == "point");
    let mood = args.get(5).map_or(Some(Mood::Happy), |s| Mood::parse(s));
    // 介面建議的 320×480，乘 2 倍像素；指著時左邊多留手的位置（同電腦版的老師）
    let room = if pointing { 256 } else { 0 };
    let (w, h) = (640 + room, 960);

    let t = Instant::now();
    let bytes = std::fs::read(path).expect("讀不到模型檔");
    let mut avatar = Avatar::load(&bytes).expect("讀模型失敗");
    let load_ms = t.elapsed().as_secs_f64() * 1e3;
    let t = Instant::now();
    let mut gpu = Offscreen::new(&avatar.model, w, h).expect("GPU 起不來");
    gpu.hand_room = room;
    let init_ms = t.elapsed().as_secs_f64() * 1e3;

    let (mut upd, mut morph, mut draw, mut total) = (vec![], vec![], vec![], vec![]);
    let (mut idle, mut last) = (vec![], vec![]);
    for i in 0..n {
        let speaking = i >= n / 2;
        let input = AvatarInput {
            state: if speaking {
                AvatarState::Speaking
            } else {
                AvatarState::Idle
            },
            mood,
            level: if speaking {
                (0.15 + 0.1 * (i as f32 * 0.7).sin()).max(0.0)
            } else {
                0.0
            },
            words: "這本書第三章在講什麼呢".into(),
            look_at,
            pointing,
        };
        let t = Instant::now();
        let frame = avatar.update(&input, 1.0 / 30.0);
        let u = t.elapsed().as_secs_f64() * 1e3;
        let (px, tm) = gpu.draw(&avatar.model, &frame);
        upd.push(u);
        morph.push(tm.morph);
        draw.push(tm.gpu);
        total.push(u + tm.morph + tm.gpu);
        if i + 1 == n / 2 {
            idle = px;
        } else {
            last = px;
        }
    }
    println!(
        "GPU：{}　{}×{}　{} 幀（前一半閒著、後一半講話）",
        gpu.gpu_name, w, h, n
    );
    println!("讀模型 {load_ms:.0}ms、開 GPU＋傳貼圖 {init_ms:.0}ms");
    for (name, v) in [
        ("動作＋骨架", &mut upd),
        ("表情 morph", &mut morph),
        ("GPU 畫＋讀回", &mut draw),
        ("一幀合計", &mut total),
    ] {
        println!(
            "{name:<10} p50 {:.2}ms  p95 {:.2}ms",
            pct(v, 0.5),
            pct(v, 0.95)
        );
    }
    if let Some(fps) = args.get(6).and_then(|s| s.parse::<f64>().ok()) {
        for (m, mood) in Mood::ALL.into_iter().map(Some).chain([None]).enumerate() {
            for i in 0..(1.5 * fps) as usize {
                let input = AvatarInput {
                    state: AvatarState::Speaking,
                    mood,
                    level: 0.0,
                    words: format!("第{m}句"),
                    look_at,
                    pointing,
                };
                let frame = avatar.update(&input, 1.0 / fps);
                let px = gpu.draw(&avatar.model, &frame).0;
                if i < 4 {
                    save(px, w, h, &out.replace(".png", &format!("-seq-{m}-{i}.png")));
                }
            }
        }
    }
    // 語氣的樣子：換句子讓語氣重算，嘴閉著看得到心情的嘴
    let mut shot = vec![];
    for i in 0..30 {
        let input = AvatarInput {
            state: AvatarState::Speaking,
            mood,
            level: 0.0,
            words: "語氣".into(),
            look_at,
            pointing,
        };
        let frame = avatar.update(&input, 1.0 / 30.0);
        if i == 9 {
            shot = gpu.draw(&avatar.model, &frame).0;
        }
    }
    save(shot, w, h, &out.replace(".png", "-mood.png"));
    let idle_out = out.replace(".png", "-idle.png");
    save(idle, w, h, &idle_out);
    save(last, w, h, &out);
    println!("閒著：{idle_out}　講話：{out}");
}

/// 讀回的是預乘 alpha，存檔前還原
fn save(mut px: Vec<u8>, w: u32, h: u32, out: &str) {
    for p in px.as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        if a > 0 && a < 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    image::save_buffer(out, &px, w, h, image::ExtendedColorType::Rgba8).expect("存不了 PNG");
}
