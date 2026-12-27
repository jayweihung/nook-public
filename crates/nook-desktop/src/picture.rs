//! 跟 Natasha 說話時附的圖（#1073）：貼上、選檔拿到的先縮小、重新編過（拍攝地點這類不會跟著出去），
//! 對話串裡畫縮圖。上傳和拿圖在 nook_core::picture，什麼時候送在 natasha。

use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::{ClipboardEntry, ClipboardItem, Image, ImageFormat};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageDecoder, ImageFormat as Kind, ImageReader, RgbaImage};
use nook_core::picture::{MAX_BYTES, SIDE};

/// 縮圖長邊的像素（畫出來最大一半，Retina 才清楚）
const THUMB: u32 = 440;
/// 解開後最多這麼大：很小的檔也可以寫成好幾萬像素見方，一解就吃光記憶體
const MAX_RAW: u64 = 512 << 20;
pub const BAD: &str = "這個檔不是能附的圖，請用 PNG 或 JPG";

/// 畫在對話串、輸入列上面的小圖；w、h 是像素
#[derive(Clone)]
pub struct Thumb {
    pub image: Arc<Image>,
    pub w: f32,
    pub h: f32,
}

/// 要附的一張：`full` 是送出去的 PNG 或 JPEG
#[derive(Clone)]
pub struct Shot {
    pub full: Arc<Vec<u8>>,
    pub thumb: Thumb,
}

/// 對話串裡附過的一張
pub enum Seen {
    Loading,
    Here(Thumb),
    /// 後端 7 天後清掉了
    Gone,
    /// 這次沒拿到，下次拿對話串時再拿
    Missed,
}

/// 上傳好了：暫時的 id 換成後端給的，手上有圖就不用再拿；還沒縮好的之後照 id 拿
pub fn settle(all: &mut HashMap<i64, Seen>, temp: i64, id: i64) {
    if let Some(p) = all.remove(&temp).filter(|p| matches!(p, Seen::Here(_))) {
        all.insert(id, p);
    }
}

/// 剪貼簿或選檔來的，還沒讀
pub enum Raw {
    File(PathBuf),
    Bytes(Vec<u8>),
}

/// 剪貼簿裡要附的圖。複製的圖檔直接收；有文字就當貼字（試算表複製時文字和圖都有）
pub fn pasted(item: &ClipboardItem) -> Vec<Raw> {
    let files: Vec<PathBuf> = (item.entries().iter())
        .filter_map(|e| match e {
            ClipboardEntry::ExternalPaths(p) => Some(p.paths().to_vec()),
            _ => None,
        })
        .flatten()
        .collect();
    if !files.is_empty() && files.iter().all(|p| named(p)) {
        return files.into_iter().map(Raw::File).collect();
    }
    if !files.is_empty() || item.text().is_some_and(|t| !t.trim().is_empty()) {
        return Vec::new();
    }
    (item.entries().iter())
        .filter_map(|e| match e {
            ClipboardEntry::Image(i) => Some(Raw::Bytes(i.bytes.clone())),
            _ => None,
        })
        .collect()
}

/// 副檔名像圖
fn named(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        let e = e.to_ascii_lowercase();
        ["png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff"].contains(&&*e)
    })
}

/// 讀進來、轉正、縮到長邊 [`SIDE`]、重新編過（慢，背景叫）
pub fn ready(raw: Raw) -> Result<Shot, &'static str> {
    let bytes = match raw {
        Raw::Bytes(b) => b,
        // 先看大小：選錯檔時不要整個讀進記憶體
        Raw::File(p) => match std::fs::metadata(&p) {
            Ok(m) if m.is_file() && m.len() <= 100 << 20 => {
                std::fs::read(&p).map_err(|_| "讀不到這個檔")?
            }
            Ok(_) => return Err(BAD),
            Err(_) => return Err("讀不到這個檔"),
        },
    };
    let (img, kind) = decode(&bytes).ok_or(BAD)?;
    let img = if img.width().max(img.height()) > SIDE {
        img.resize(SIDE, SIDE, image::imageops::FilterType::CatmullRom)
    } else {
        img
    };
    let photo = matches!(kind, Kind::Jpeg | Kind::WebP);
    let full = encode(&img, photo).ok_or("這張圖太大，附不上去")?;
    Ok(Shot {
        full: Arc::new(full),
        thumb: small(&img).ok_or(BAD)?,
    })
}

/// 後端給的圖 → 縮圖
pub fn thumb(bytes: &[u8]) -> Option<Thumb> {
    small(&decode(bytes)?.0)
}

/// 後端給的圖，照原本的大小（回答裡書的圖，放大要看得清楚）
pub fn whole(bytes: Vec<u8>) -> Option<Thumb> {
    let (w, h) = open(&bytes)?.0.dimensions();
    Some(Thumb {
        image: crate::library::cover(bytes)?,
        w: w as f32,
        h: h as f32,
    })
}

/// 只讀檔頭：解開後太大的在這裡就擋掉
fn open(bytes: &[u8]) -> Option<(impl ImageDecoder + '_, Kind)> {
    let r = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let kind = r.format()?;
    let d = r.into_decoder().ok()?;
    (d.total_bytes() <= MAX_RAW).then_some((d, kind))
}

fn decode(bytes: &[u8]) -> Option<(DynamicImage, Kind)> {
    let (mut d, kind) = open(bytes)?;
    let turn = d.orientation().ok()?;
    let mut img = DynamicImage::from_decoder(d).ok()?;
    img.apply_orientation(turn);
    Some((img, kind))
}

/// 截圖用 PNG（字才清楚），照片或 PNG 太大用 JPEG
fn encode(img: &DynamicImage, photo: bool) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    if !photo {
        img.write_to(&mut Cursor::new(&mut out), Kind::Png).ok()?;
        if out.len() <= MAX_BYTES {
            return Some(out);
        }
    }
    // JPEG 沒有透明：墊白底
    let mut flat = RgbaImage::from_pixel(img.width(), img.height(), image::Rgba([255; 4]));
    image::imageops::overlay(&mut flat, &img.to_rgba8(), 0, 0);
    let flat = DynamicImage::from(flat).to_rgb8();
    [88, 70, 50].into_iter().find_map(|q| {
        out.clear();
        flat.write_with_encoder(JpegEncoder::new_with_quality(&mut out, q))
            .ok()?;
        (out.len() <= MAX_BYTES).then(|| std::mem::take(&mut out))
    })
}

fn small(img: &DynamicImage) -> Option<Thumb> {
    let img = if img.width().max(img.height()) > THUMB {
        img.thumbnail(THUMB, THUMB)
    } else {
        img.clone()
    };
    let mut out = Vec::new();
    (DynamicImage::from(img.to_rgba8()).write_to(&mut Cursor::new(&mut out), Kind::Png)).ok()?;
    Some(Thumb {
        image: Arc::new(Image::from_bytes(ImageFormat::Png, out)),
        w: img.width() as f32,
        h: img.height() as f32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::ExternalPaths;

    fn bytes(w: u32, h: u32, kind: Kind) -> Vec<u8> {
        let mut out = Vec::new();
        DynamicImage::new_rgb8(w, h)
            .write_to(&mut Cursor::new(&mut out), kind)
            .unwrap();
        out
    }

    #[test]
    fn 大圖縮到長邊2000_截圖還是png_照片還是jpeg() {
        let s = ready(Raw::Bytes(bytes(3000, 1500, Kind::Png))).unwrap();
        let (img, kind) = decode(&s.full).unwrap();
        assert_eq!((img.width(), img.height(), kind), (2000, 1000, Kind::Png));
        assert_eq!((s.thumb.w, s.thumb.h), (440., 220.));
        let s = ready(Raw::Bytes(bytes(300, 200, Kind::Jpeg))).unwrap();
        let (img, kind) = decode(&s.full).unwrap();
        assert_eq!((img.width(), img.height(), kind), (300, 200, Kind::Jpeg));
        assert!(ready(Raw::Bytes(b"%PDF-1.7".to_vec())).is_err());
    }

    /// 手機照片：照 EXIF 轉正，EXIF（拍攝地點也在裡面）不留
    #[test]
    fn 照片轉正_exif不留() {
        let jpg = bytes(300, 200, Kind::Jpeg);
        // APP1：TIFF 小端，一個 IFD 項目 Orientation(0x0112)=6（要順時針轉 90 度）
        let mut exif = b"Exif\0\0II\x2a\0\x08\0\0\0\x01\0".to_vec();
        exif.extend([0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0]);
        let mut with = jpg[..2].to_vec();
        with.extend([0xff, 0xe1]);
        with.extend(((exif.len() + 2) as u16).to_be_bytes());
        with.extend(&exif);
        with.extend(&jpg[2..]);
        let s = ready(Raw::Bytes(with)).unwrap();
        let (img, _) = decode(&s.full).unwrap();
        assert_eq!((img.width(), img.height()), (200, 300));
        assert!(!s.full.windows(4).any(|w| w == b"Exif"));
    }

    /// 檔很小、說自己是 30000×30000 的 PNG：不解
    #[test]
    fn 解開太大的不收() {
        let mut png = bytes(4, 4, Kind::Png);
        // IHDR：第 12 位元組起是「IHDR」、寬、高…共 17 個位元組，後面接它的 CRC
        png[16..20].copy_from_slice(&30_000u32.to_be_bytes());
        png[20..24].copy_from_slice(&30_000u32.to_be_bytes());
        let crc = !png[12..29].iter().fold(!0u32, |c, b| {
            (0..8).fold(c ^ u32::from(*b), |c, _| {
                (c >> 1) ^ (0xedb8_8320 & (c & 1).wrapping_neg())
            })
        });
        png[29..33].copy_from_slice(&crc.to_be_bytes());
        // 檔頭是好的，擋下來的是大小
        let r = ImageReader::with_format(Cursor::new(&png), Kind::Png);
        assert_eq!(r.into_dimensions().unwrap(), (30_000, 30_000));
        assert!(open(&png).is_none());
        assert!(open(&bytes(4, 4, Kind::Png)).is_some());
    }

    /// 雜訊的 PNG 壓不小：改 JPEG，不超過後端收的大小
    #[test]
    fn png太大改jpeg() {
        let mut n = 1u32;
        let img = RgbaImage::from_fn(2000, 1600, |_, _| {
            n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let [a, b, c, _] = n.to_be_bytes();
            image::Rgba([a, b, c, 255])
        });
        let out = encode(&DynamicImage::from(img), false).unwrap();
        assert!(out.len() <= MAX_BYTES && out.starts_with(b"\xff\xd8\xff"));
    }

    #[test]
    fn 貼上_有字照貼字_圖和圖檔才附() {
        let png = Image::from_bytes(ImageFormat::Png, bytes(4, 4, Kind::Png));
        assert_eq!(pasted(&ClipboardItem::new_image(&png)).len(), 1);
        assert!(pasted(&ClipboardItem::new_string("字".into())).is_empty());
        let both = ClipboardItem {
            entries: vec![
                ClipboardEntry::String("1\t2".to_owned().into()),
                ClipboardEntry::Image(png),
            ],
        };
        assert!(pasted(&both).is_empty());
        let files = |names: &[&str]| ClipboardItem {
            entries: vec![ClipboardEntry::ExternalPaths(ExternalPaths(
                names.iter().map(PathBuf::from).collect(),
            ))],
        };
        assert_eq!(pasted(&files(&["a.png", "b.JPG"])).len(), 2);
        assert!(pasted(&files(&["a.png", "b.pdf"])).is_empty());
    }
}
