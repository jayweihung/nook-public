//! 量回音消除：餵喇叭放的和麥克風收的（單聲道 s16le），印消掉幾 dB、她在念時有沒有停。
//!
//! ```sh
//! cargo run -p common-voice-cpal --features mic --example echo -- far.raw 48000 mic.raw [mine.raw]
//! ```
//! `mic.raw` 是 16kHz，麥克風收到她的聲音；`mine.raw` 是他講的（一樣 16kHz、一樣長），加進麥克風。
//! 照 App 那樣，先小聲時喇叭放小、0.1 秒後麥克風收到的也變小。聲音檔不要放進 git。

use common_voice::live::{Event, Hers, Live};
use common_voice::speech::rms;
use common_voice_cpal::{echo::Echo, LOW};

fn read(p: &str) -> Vec<f32> {
    let b = std::fs::read(p).unwrap_or_else(|e| panic!("{p}：{e}"));
    (b.as_chunks::<2>().0.iter())
        .map(|&b| i16::from_le_bytes(b) as f32 / 32768.0)
        .collect()
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [far, rate, mic, mine @ ..] = &a[..] else {
        panic!("用法：far.raw 取樣率 mic.raw [mine.raw]");
    };
    let rate: u32 = rate.parse().expect("取樣率");
    let (far, mic) = (read(far), read(mic));
    let mine = mine.first().map(|p| read(p)).unwrap_or_default();
    let (mut echo, live) = (Echo::default(), Live::lasting(true));
    let (mut n, mut ready, mut gain) = (0, false, [1.0f32; 4]);
    let (mut before, mut after) = (Vec::new(), Vec::new());
    for (i, m) in mic.chunks(640).enumerate() {
        let to = ((i + 1) * rate as usize / 25).min(far.len());
        let f: Vec<f32> = far[n..to].iter().map(|s| s * gain[0]).collect();
        n = to;
        let m: Vec<i16> = (m.iter().enumerate())
            .map(|(j, s)| s * gain[3] + mine.get(i * 640 + j).unwrap_or(&0.0))
            .map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16)
            .collect();
        let s = echo.clean(&f, rate, &m).expect("消不了");
        gain.copy_within(0..3, 1);
        let t = i as f32 * 0.04;
        if echo.ready() != ready {
            ready = !ready;
            println!("{t:6.2} 秒 {}", if ready { "學會了" } else { "重學" });
        }
        live.learning(!ready);
        if let Some(e) = live.hear(&s, Hers::Speaking).and_then(|h| h.event) {
            println!("{t:6.2} 秒 {e:?}");
            match e {
                Event::Duck => gain[0] = LOW,
                Event::Back | Event::Cut => gain[0] = 1.0,
                _ => {}
            }
        }
        before.extend(m);
        after.extend(s);
    }
    for (i, (a, b)) in before.chunks(80_000).zip(after.chunks(80_000)).enumerate() {
        let (a, b) = (rms(a), rms(b));
        let d = 20.0 * (a / b.max(1e-6)).log10();
        println!(
            "{:3}–{:3} 秒 麥克風 {a:.4} 消完 {b:.4} 少 {d:.1} dB",
            i * 5,
            i * 5 + 5
        );
    }
}
