//! 她念到一半停下來的紀錄：下次說「打斷不了」時查得出那時怎麼了（#1244）。
//! 只有時刻、停還是接著念、哪一種停法、麥克風多大聲（減掉她的聲音之後、之前）；沒有聲音、沒有字。
//! 每次送聽寫也一行：她在不在念、幾秒、多大聲、他平常多大聲、跟她正在放的有多像、開麥幾秒、
//! 聽寫回了幾個字（只有數字）、送了沒（#1488 冒出他沒說的字、#1552 講了沒反應）。
//! 只留在這台，登出就刪。

use std::io::Write;
use std::path::{Path, PathBuf};

use nook_core::chat::{Said, Size, HER_SOUND, TOO_FAINT, UNCLEAR};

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

/// 一段聲音聽寫完了
pub(super) fn heard(s: &Size, got: &Said) {
    if let Some(p) = file() {
        let _ = add(&p, &size(s, got));
    }
}

fn size(s: &Size, got: &Said) -> String {
    let what = match got {
        Said::Text(_) => "當成他說的",
        Said::Hold => "等一下",
        Said::Again => "不是他或沒字",
        Said::Drop => "作廢",
        Said::Error { why, .. } if why == TOO_FAINT => "太小聲",
        Said::Error { why, .. } if why == HER_SOUND => "像她的聲音",
        Said::Error { why, .. } if why == UNCLEAR => "聽不出字",
        Said::Error { .. } => "沒接上",
    };
    let her = if s.over { "她在念" } else { "她沒在念" };
    let usual = s.usual.map_or("不知道".into(), |u| format!("{u:.4}"));
    let alike = s.alike.map_or("沒比".into(), |a| format!("{a:.2}"));
    let words = s.words.map_or("沒有".into(), |n| n.to_string());
    let at = chrono::Local::now().format("%m-%d %H:%M:%S%.3f");
    format!(
        "{at} 聽寫 {her} 秒 {:.1} 最大 {:.4} 平常 {usual} 像 {alike} 開麥 {:.1} 字 {words} {what}\n",
        s.secs, s.level, s.open
    )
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
    fn 聽寫那行只有數字_不帶他說的字() {
        let s = Size {
            over: true,
            secs: 0.9,
            level: 0.0112,
            usual: None,
            alike: None,
            open: 1.2,
            words: Some(4),
        };
        let l = size(&s, &Said::Text("那麼快點".into()));
        assert!(
            l.ends_with(
                " 聽寫 她在念 秒 0.9 最大 0.0112 平常 不知道 像 沒比 開麥 1.2 字 4 當成他說的\n"
            ),
            "{l}"
        );
        // 「等一下」：那行剩下的字全是固定的說法，原字不會多出來
        let l = size(&s, &Said::Hold);
        assert!(l.ends_with(" 開麥 1.2 字 4 等一下\n"), "{l}");
        let s = Size {
            alike: Some(0.912),
            words: None,
            ..s
        };
        let hers = Said::Error {
            why: HER_SOUND.into(),
            login: false,
        };
        let l = size(&s, &hers);
        assert!(l.contains(" 像 0.91 開麥 1.2 字 沒有 像她的聲音\n"), "{l}");
        let other = Said::Error {
            why: "伺服器說了什麼".into(),
            login: false,
        };
        assert!(size(&s, &other).ends_with(" 沒接上\n"));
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
