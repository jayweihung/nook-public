//! 她念到一半停下來的紀錄：下次說「打斷不了」時查得出那時怎麼了（#1244）。
//! 只有時刻、停還是接著念、哪一種停法、麥克風多大聲（減掉她的聲音之後、之前）；沒有聲音、沒有字。
//! 只留在這台，登出就刪。

use std::io::Write;
use std::path::{Path, PathBuf};

/// 滿了就把前一份換掉重寫：最多留兩份
const MAX: u64 = 64 * 1024;

fn file() -> Option<PathBuf> {
    let d = nook_core::cache::default_dir().ok()?;
    Some(d.parent()?.join("stops.log"))
}

pub(super) fn note(what: &str, layer: &str, now: f32, raw: f32) {
    if let Some(p) = file() {
        // 記不進去不影響聊天
        let _ = add(&p, &line(what, layer, now, raw));
    }
}

fn line(what: &str, layer: &str, now: f32, raw: f32) -> String {
    let at = chrono::Local::now().format("%m-%d %H:%M:%S%.3f");
    format!("{at} {what} {layer} {now:.4} {raw:.4}\n")
}

fn add(p: &Path, line: &str) -> std::io::Result<()> {
    if p.metadata().is_ok_and(|m| m.len() >= MAX) {
        std::fs::rename(p, p.with_extension("old"))?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)?;
    f.write_all(line.as_bytes())
}

pub(crate) fn forget() {
    if let Some(p) = file() {
        remove(&p);
    }
}

fn remove(p: &Path) {
    for p in [&p.with_extension("old"), p] {
        let _ = std::fs::remove_file(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 時間的格式寫錯，[`format!`] 會讓整個 App 當掉（12/27 真的開才看到）
    #[test]
    fn 一行寫得出來() {
        let l = line("停", "確認才停", 0.0312, 0.);
        assert_eq!(l.split(' ').count(), 6, "{l}");
        assert!(l.ends_with(" 停 確認才停 0.0312 0.0000\n"), "{l}");
    }

    #[test]
    fn 記滿了只留兩份() {
        let d = std::env::temp_dir().join(format!("nook-stops-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("stops.log");
        let line = "x".repeat(1023) + "\n";
        (0..200).for_each(|_| add(&p, &line).unwrap());
        let size = |p: &Path| p.metadata().unwrap().len();
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2);
        assert!(size(&p) <= MAX && size(&p.with_extension("old")) <= MAX);
        // 登出兩份都刪；跟著聊天的東西一起丟（`natasha_reset`）
        remove(&p);
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        assert!(include_str!("../natasha.rs")
            .contains("nook_core::chat::forget();\n        stops::forget();"));
        std::fs::remove_dir_all(d).unwrap();
    }
}
