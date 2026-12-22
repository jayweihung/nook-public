//! 對真的 Herdr 手動跑：`cargo test -p nook-herdr --test real -- --ignored --nocapture <名字>`

use std::time::{Duration, Instant};

use nook_herdr::{cell, Asked, Herdr, Question, Said, Stop, Watch};

/// 要有人從 ssh 接著才有得看
#[test]
#[ignore]
fn 這台有沒有人接進來() {
    let all = cell::procs();
    assert!(all.iter().any(|p| p.pid == std::process::id()));
    println!(
        "{} 支，有人接進來：{}",
        all.len(),
        cell::visited(&all, None)
    );
}

/// 先在 `NOOK_ASK_ROOT` 那個 Wiki 資料夾開好本機 Natasha。只用不介意別台看到的範例
#[test]
#[ignore]
fn 真的問一次() {
    let root = std::env::var_os("NOOK_ASK_ROOT").expect("NOOK_ASK_ROOT");
    let root = std::fs::canonicalize(root).unwrap();
    let h = Herdr::find(&root).unwrap();
    let q = Question {
        text: "這個資料夾在講什麼？兩句就好".into(),
        ..Default::default()
    };
    let mut a = Asked::write(&root, &q).unwrap();
    // 接著別台就說一聲再送，等於按了「仍然要問」
    let c = match h.send(&mut a, false) {
        Err(Stop::Linked) => {
            println!("這台接著別台，照樣送");
            h.send(&mut a, true)
        }
        r => r,
    }
    .unwrap();
    let mut w = Watch::new(&root, &c, &a).unwrap();
    let start = Instant::now();
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let said = w.poll();
        println!("{:?} {:?} {said:?}", start.elapsed(), h.status(&c));
        match said {
            Said::Done(_) => return,
            s @ (Said::Lost | Said::Failed(_)) => panic!("{s:?}"),
            _ => assert!(start.elapsed() < Duration::from_secs(120)),
        }
    }
}
