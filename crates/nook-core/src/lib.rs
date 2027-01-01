//! Nook 的共用核心：連線、登入、快取、同步、Natasha 對話狀態機（設計稿 1214-2345-Nook設計稿v3.html §1.1）。

pub mod anim;
pub mod anna;
pub mod api;
pub mod asked;
pub mod audio;
pub mod avatar_file;
pub mod board;
pub mod bold;
pub mod cache;
pub mod changes;
pub mod chat;
pub mod chip_text;
pub mod circuit;
pub mod classroom;
pub mod curation;
pub use common_voice::{ear, open_mic, slot};
pub mod eda;
pub mod find;
pub mod flow;
pub mod fsm;
pub mod game;
pub mod gds;
pub mod hand;
pub mod handoff;
pub mod hot;
pub mod ink_sync;
pub mod items;
pub mod journey;
pub mod kept;
pub mod lab;
pub mod lesson;
pub mod links;
pub mod llm;
pub mod look;
pub mod math;
pub mod media;
pub mod mychip;
pub mod natasha;
pub mod netlist;
pub mod picture;
pub mod place;
pub mod play;
pub mod podcast;
pub mod proto;
pub mod quiz;
pub mod reader;
pub mod say;
pub mod sch;
pub mod scope;
pub mod seat;
pub mod shelf;
pub mod skip_test;
pub mod spot;
pub mod sweep;
pub mod thread;
pub mod trend;
pub mod tutor_books;
pub mod typing;
pub mod upload;
pub mod voices;
pub mod wave;
pub mod wiki;
pub mod wiki_home;
pub mod wiki_queue;
pub mod wiki_read;
pub mod wiki_sources;
pub mod words;
pub mod write;
pub mod yt;

/// 登出各平台共用的那段：叫後端撤掉這把金鑰、清掉下載的書和晶片頁下載的檔（`eda`，見 [`eda::dir`]）。
/// 後端撤不掉（沒網路）照樣清，錯都回，讓畫面說一聲。金鑰本身存在各平台的保管（Keychain、Keystore），由呼叫端刪
pub fn sign_out(
    api: Option<&api::Client>,
    books: Option<&cache::BookCache>,
    eda: Option<&std::path::Path>,
) -> Result<(), String> {
    let mut errs = Vec::new();
    // 先清本機的書再叫後端：撤金鑰網路慢時最多等幾十秒，這段時間新登入的帳號下載的書不能被清掉
    if let Some(Err(e)) = books.map(|c| c.clear()) {
        errs.push(format!("清不掉下載的書：{e}"));
    }
    if let Some(Err(e)) = eda.map(eda::clear) {
        errs.push(format!("清不掉下載的波形和範例：{e}"));
    }
    // 沒有 Client（剛好失效、已經拿掉）也照樣清書
    if let Some(Err(e)) = api.map(api::Client::logout) {
        errs.push(format!("後端沒撤掉金鑰：{e}"));
    }
    if errs.is_empty() {
        Ok(())
    } else {
        Err(errs.join("；"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn cache_with_a_book(tag: &str) -> (cache::BookCache, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("nook-signout-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let c = cache::BookCache::open(&dir).unwrap();
        let mut p = c.begin(1, cache::BookKind::Pdf).unwrap();
        p.write_all(b"%PDF-1.7").unwrap();
        c.commit(p).unwrap();
        assert!(c.get(1).is_some());
        (c, dir)
    }

    #[test]
    fn 登出_後端撤不掉照樣清書_沒有_client_也清() {
        let (c, dir) = cache_with_a_book("a");
        // 9 號埠沒人聽：撤不掉，錯要回，書照清
        let api = api::Client::new("http://127.0.0.1:9", Some(api::Token("k".into()))).unwrap();
        // 自己模擬的波形、下載的範例也不留；旁邊別的檔不動
        let eda = dir.join("eda");
        std::fs::create_dir_all(eda.join("run-1")).unwrap();
        std::fs::write(eda.join("run-1/wave.vcd"), "x").unwrap();
        std::fs::write(dir.join("keep.txt"), "x").unwrap();
        let e = sign_out(Some(&api), Some(&c), Some(&eda)).unwrap_err();
        assert!(e.starts_with("後端沒撤掉金鑰"), "{e}");
        assert!(c.get(1).is_none());
        assert!(!eda.exists() && dir.join("keep.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);

        let (c, dir) = cache_with_a_book("b");
        // 沒開過晶片頁：沒有那個資料夾不算錯
        assert_eq!(sign_out(None, Some(&c), Some(&dir.join("eda"))), Ok(()));
        assert!(c.get(1).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
