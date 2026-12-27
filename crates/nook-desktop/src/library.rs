//! 書庫（第 1 步）：書架上的書、封面、進度；點了下載（快取沒有的話）、拿上次位置和劃線，交給閱讀器頁面。
//! 網路都在背景執行緒跑（nook-core 是同步的 ureq），結果回到畫面執行緒才改狀態。

use std::sync::Arc;

use gpui_kit::{Image, ImageFormat};
use nook_core::api::{BookFormat, Client, Got, Token, MAX_BOOK_BYTES};
use nook_core::cache::BookKind;
use nook_core::reader::{self, Start};

use crate::web;

/// 用這把金鑰連後端
pub fn client(token: Token) -> Option<Arc<Client>> {
    match Client::new(&crate::login::site(), Some(token)) {
        Ok(c) => Some(Arc::new(match web::books() {
            Some(b) => {
                // 單字的佇列只認一個帳號：換了人就清掉上一個的
                b.words().bind(&c);
                c.keep_in(b.kept())
            }
            None => c,
        })),
        Err(e) => {
            eprintln!("nook: 後端網址不能用：{e}");
            None
        }
    }
}

/// 開不了的原因；true 是這本不在了、看不到了
type Failed = (String, bool);

/// 背景跑：快取沒有就下載，再拿進度、劃線、書籤（這幾個拿不到不擋開書）
pub fn fetch(api: &Client, id: u64, kind: BookKind, seen: &Got) -> Result<Start, Failed> {
    let cache = web::books().ok_or(("開不了書的快取".into(), false))?;
    if cache.get(id).is_none() {
        let mut part = cache
            .begin(id, kind)
            .map_err(|e| (format!("存不了書：{e}"), false))?;
        let got = api
            .download_book(id as i64, &mut part, MAX_BOOK_BYTES, seen)
            .map_err(|e| (format!("下載失敗：{e}"), e.gone()))?;
        if kind != kind_of(got) {
            return Err(("書檔的格式跟書庫寫的不一樣".into(), false));
        }
        cache
            .commit(part)
            .map_err(|e| (format!("存不了書：{e}"), false))?;
    }
    Ok(reader::start(api, cache, id, kind))
}

fn kind_of(f: BookFormat) -> BookKind {
    match f {
        BookFormat::Pdf => BookKind::Pdf,
        BookFormat::Epub => BookKind::Epub,
    }
}

/// 封面：只收 PNG、JPEG、WebP、GIF（看檔頭），其他（例如 SVG）不畫
pub fn cover(bytes: Vec<u8>) -> Option<Arc<Image>> {
    let f = match bytes.as_slice() {
        [0x89, b'P', b'N', b'G', ..] => ImageFormat::Png,
        [0xff, 0xd8, 0xff, ..] => ImageFormat::Jpeg,
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => ImageFormat::Webp,
        [b'G', b'I', b'F', b'8', ..] => ImageFormat::Gif,
        _ => return None,
    };
    Some(Arc::new(Image::from_bytes(f, bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_sniffs_raster_only() {
        assert!(cover(b"\x89PNG\r\n".to_vec()).is_some());
        assert!(cover(b"\xff\xd8\xff\xe0".to_vec()).is_some());
        assert!(cover(b"<svg xmlns=".to_vec()).is_none());
        assert!(cover(Vec::new()).is_none());
    }
}
