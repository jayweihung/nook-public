//! 跟 Natasha 說話時附的圖（#1073），桌面和 Android 共用：先 `POST /api/chat/attachments` 拿 id，再跟著那句
//! 送 `attachment_ids`（[`Client::say`]）；對話串裡照 id 拿縮圖。圖由畫面先縮小、重新編過才交進來
//! （手機照片裡的拍攝地點不會跟著出去），檔名也不送。

use common_pad::carry::Packed;
use common_pad::Pad;
use serde::Deserialize;

use crate::api::{check_detail, copy_limited, ApiError, Client, Result};

/// 一句最多幾張（後端 IMAGES_MAX）
pub const MAX: usize = 3;
/// 送出前縮到長邊這麼多像素
pub const SIDE: u32 = 2000;
/// 一張最大（後端 IMAGE_MAX_BYTES）
pub const MAX_BYTES: usize = 3_500_000;
/// 有圖但沒寫字：後端要有字才收，畫面先講
pub const NEED_WORDS: &str = "跟圖一起打一句話再送";
/// 多的那幾張不收
pub const TOO_MANY: &str = "一次最多附 3 張圖";
/// 附滿了又帶板子
pub const BOARD_TOO: &str = "一次最多 3 張圖，手寫板也算一張：拿掉一張圖，或這句不帶板子";
/// 圖還在縮就按送出、說完一句
pub const FITTING: &str = "圖還在準備，等一下再送";

/// 對話串裡那句附過的圖（7 天後後端清掉）
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
pub struct Picture {
    pub id: i64,
}

/// 照開頭幾個位元組認格式：（MIME、副檔名）。畫面只會編成這兩種
fn kind(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(("image/png", "png"))
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some(("image/jpeg", "jpg"))
    } else {
        None
    }
}

/// 檔頭是 PNG、JPEG、WebP、GIF
pub fn raster(b: &[u8]) -> bool {
    matches!(
        b,
        [0x89, b'P', b'N', b'G', ..]
            | [0xff, 0xd8, 0xff, ..]
            | [
                b'R',
                b'I',
                b'F',
                b'F',
                _,
                _,
                _,
                _,
                b'W',
                b'E',
                b'B',
                b'P',
                ..
            ]
            | [b'G', b'I', b'F', b'8', ..]
    )
}

/// 新的一塊手寫板；`device`：這台的短代號（電腦 d、手機 p）
pub fn board(device: &str) -> Pad {
    let id = uuid::Uuid::new_v4();
    Pad::new(&id.to_string(), &format!("{device}{}", id.simple()))
}

/// 問題帶著上次那張圖卻被退回來：圖可能清掉了，忘掉那個 id，他再按一次才重傳
pub fn board_lost(e: &ApiError) -> bool {
    matches!(e, ApiError::Refused(..) | ApiError::Http(400..=499))
}

impl Client {
    /// 送出那一刻的板子（#1300）→ 圖的 id；沒改過的用上次那張，不重傳
    pub fn send_board(&self, b: &Packed) -> Result<i64> {
        b.same.map_or_else(|| self.send_picture(&b.png), Ok)
    }

    /// 上傳一張（PNG 或 JPEG）→ id。後端不收的原因照原話回
    pub fn send_picture(&self, bytes: &[u8]) -> Result<i64> {
        let (mime, ext) = kind(bytes).ok_or(ApiError::Parse("只能附圖片".into()))?;
        if bytes.len() > MAX_BYTES {
            return Err(ApiError::TooLarge(MAX_BYTES as u64));
        }
        // 分隔線不能出現在圖裡：每次換一個隨機的
        let line = format!("nook-{}", uuid::Uuid::new_v4().simple());
        let mut body = format!(
            "--{line}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"image.{ext}\"\r\nContent-Type: {mime}\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(bytes);
        body.extend_from_slice(format!("\r\n--{line}--\r\n").as_bytes());
        let resp = self
            .agent()
            .post(self.url("/api/chat/attachments"))
            .header("Authorization", self.bearer()?)
            .header(
                "Content-Type",
                format!("multipart/form-data; boundary={line}"),
            )
            .send(&body[..])?;
        Ok(check_detail(resp)?.body_mut().read_json::<Picture>()?.id)
    }

    /// 自己附過的圖。過期清掉的回 `None`
    pub fn picture(&self, id: i64) -> Result<Option<Vec<u8>>> {
        let resp = match self.get(&format!("/api/chat/attachments/{id}"), &[]) {
            Err(ApiError::Http(404)) => return Ok(None),
            r => r?,
        };
        let mut out = Vec::new();
        copy_limited(resp, &mut out, MAX_BYTES as u64)?;
        Ok(Some(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tests::{client, reply, serve_many};
    use crate::natasha::{Line, Seeing};

    const JSON: &str = "Content-Type: application/json\r\n";
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nxyz";

    #[test]
    fn 上傳拿id_再跟著那句送() {
        let (base, h) = serve_many(vec![
            reply("200 OK", JSON, br#"{"id":7,"filename":"image.png"}"#),
            reply("200 OK", JSON, br#"{"id":1,"job":2}"#),
            reply("200 OK", JSON, br#"{"id":3,"job":4}"#),
        ]);
        let c = client(&base);
        let id = c.send_picture(PNG).unwrap();
        assert_eq!(id, 7);
        let see = Seeing {
            screen: "natasha",
            ..Default::default()
        };
        c.say("這張在講什麼", see.clone(), &[id], false, || None)
            .unwrap();
        c.say("沒有圖", see, &[], true, || None).unwrap();
        let got = h.join().unwrap();
        assert!(
            got[0].starts_with("post /api/chat/attachments "),
            "{}",
            got[0]
        );
        assert!(got[0].contains("multipart/form-data; boundary=nook-"));
        assert!(got[0].contains("name=\"file\"; filename=\"image.png\""));
        let body = got[1].split_whitespace().collect::<String>();
        assert!(body.contains(r#""attachment_ids":[7]"#), "{body}");
        // 沒附圖的照舊，不多帶欄位
        assert!(!got[2].contains("attachment_ids"), "{}", got[2]);
        // 打字的不帶 spoken，用講的才帶
        assert!(!body.contains("spoken"), "{body}");
        let spoken = got[2].split_whitespace().collect::<String>();
        assert!(spoken.contains(r#""spoken":true"#), "{spoken}");
    }

    #[test]
    fn 後端不收的照原話講_過期的是沒有() {
        let why = "這張圖打不開，請換一張";
        let (base, h) = serve_many(vec![
            reply(
                "400 Bad Request",
                JSON,
                serde_json::json!({ "detail": why }).to_string().as_bytes(),
            ),
            reply("404 Not Found", JSON, br#"{"detail":"x"}"#),
            reply("200 OK", "Content-Type: image/png\r\n", PNG),
        ]);
        let c = client(&base);
        assert_eq!(c.send_picture(PNG).unwrap_err().to_string(), why);
        assert_eq!(c.picture(7).unwrap(), None);
        assert_eq!(c.picture(8).unwrap().as_deref(), Some(PNG));
        let got = h.join().unwrap();
        assert!(
            got[1].starts_with("get /api/chat/attachments/7 "),
            "{}",
            got[1]
        );
    }

    #[test]
    fn 不是圖_太大的不送() {
        let c = client("http://127.0.0.1:9");
        assert!(matches!(
            c.send_picture(b"%PDF-1.7"),
            Err(ApiError::Parse(_))
        ));
        let mut big = PNG.to_vec();
        big.resize(MAX_BYTES + 1, 0);
        assert!(matches!(c.send_picture(&big), Err(ApiError::TooLarge(_))));
    }

    #[test]
    fn 對話串裡附過的圖() {
        let l: Line = serde_json::from_value(serde_json::json!({
            "id": 1, "from": "owner", "body": "看", "attachments": [{"id": 7}, {"id": "壞"}]
        }))
        .unwrap();
        assert_eq!(l.pictures, [Picture { id: 7 }]);
    }
}
