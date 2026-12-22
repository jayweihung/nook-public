//! Wiki 頁裡的朗讀音檔（網頁 `<audio src>`、詞彙表 `<span class="say" data-src>`）：
//! [`crate::wiki::prepare`] 換成 `[▶](<audio:網址>)` 連結，點了用 [`clip`] 拿檔（帶金鑰，#5901 起 Nook 金鑰讀得到 /wiki/）、
//! 解 mp3、照 `#t=起,迄` 切出那段，回單聲道 s16 給各平台的念稿播放器播（桌面 cpal、Android AudioTrack）。
//! 網址是後端 /page 的 `audio` 解好的（#5906），只收 `/wiki/`、`/static/` 開頭，`.`／`..` 段擋掉。
//! 單字沒剪好音檔的換成 `[▶](<say:字>)`，跟網頁退回瀏覽器 TTS 一樣，改用念稿念那個字（[`fetch`] 兩種都收）。

use std::io::{Cursor, Read};

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::api::{copy_limited, ApiError, Client, Result};

/// 頁面上音檔連結的開頭
pub const AUDIO_URL: &str = "audio:";
/// 沒剪好音檔的單字：`say:<百分比編碼的字>`，用念稿（/knowledge/agents/say）念
pub const SAY_URL: &str = "say:";
/// 念一個字的聲音最多收這麼多（s16le，44.1kHz 約 11 秒）
const MAX_SAY: u64 = 1024 * 1024;

/// 一個音檔最多下載幾個 byte、切出來最多幾秒（念一段課文用不到這麼多）
const MAX_BYTES: u64 = 30 * 1024 * 1024;
const MAX_SECS: f64 = 10.0 * 60.0; // 單聲道 44.1kHz 約 53MB

/// 要播的那段：哪個檔、從幾秒到幾秒
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    /// 已編碼好的路徑（`/wiki/…` 或 `/static/…`）
    pub path: String,
    pub from: f64,
    pub to: Option<f64>,
}

/// 後端給的網址 → 能不能放進連結（站外、範本字串、會弄壞 markdown 的字都不放）
pub fn linkable(url: &str) -> bool {
    (url.starts_with("/wiki/") || url.starts_with("/static/"))
        && !url.contains(['<', '>', '|', '\n', '\r', '{'])
}

/// `say:` 連結 → 要念的字（1–60 字、沒有控制字元）；不是就 None
pub fn say_text(link: &str) -> Option<String> {
    let w = percent_decode(link.strip_prefix(SAY_URL)?)?;
    let w = w.trim();
    (!w.is_empty() && w.chars().count() <= 60 && !w.chars().any(char::is_control))
        .then(|| w.to_owned())
}

/// 是 [`fetch`] 收的連結（`audio:` 或 `say:`，格式對）
pub fn playable(link: &str) -> bool {
    parse(link).is_some() || say_text(link).is_some()
}

/// 點到的 `audio:` 或 `say:` 連結 → （取樣率, 單聲道 s16le）；兩種都不是回 None。背景執行緒叫
pub fn fetch(api: &Client, link: &str) -> Option<Result<(u32, Vec<u8>)>> {
    if let Some(c) = parse(link) {
        return Some(clip(api, &c));
    }
    let w = say_text(link)?;
    Some(api.tts(&w).and_then(|(rate, body)| {
        let mut b = Vec::new();
        body.take(MAX_SAY)
            .read_to_end(&mut b)
            .map_err(|e| ApiError::from(ureq::Error::from(e)))?;
        Ok((rate, b))
    }))
}

/// 點到的連結（`audio:` 開頭，可能百分比編碼過）→ 要播的那段；不是音檔連結、路徑不對是 None
pub fn parse(link: &str) -> Option<Clip> {
    let raw = percent_decode(link.strip_prefix(AUDIO_URL)?)?;
    let (path, frag) = raw.split_once('#').unwrap_or((&raw, ""));
    let base = ["/wiki/", "/static/"]
        .into_iter()
        .find(|b| path.starts_with(b))?;
    let rest = &path[base.len()..];
    if rest.contains('?') {
        return None;
    }
    let path = format!("{base}{}", crate::wiki::slug_path(rest).ok()?);
    let (from, to) = frag
        .strip_prefix("t=")
        .map(|t| {
            let (a, b) = t.split_once(',').unwrap_or((t, ""));
            (a.parse().ok(), b.parse().ok())
        })
        .unwrap_or((None, None));
    let from: f64 = from
        .filter(|f: &f64| f.is_finite() && *f >= 0.0)
        .unwrap_or(0.0);
    let to = to.filter(|t: &f64| t.is_finite() && *t > from);
    Some(Clip { path, from, to })
}

/// 聲波圖畫幾條：手機窄的那條也分得開
pub const BARS: usize = 120;

/// 逐句剪好的小檔（`…/say/….mp3`，幾秒鐘）：播的時候畫聲波圖。整集的原檔幾十分鐘，不畫（同網頁 wikiWave）
pub fn is_line(link: &str) -> bool {
    parse(link).is_some_and(|c| {
        let mut p = c.path.rsplit('/');
        p.next().is_some_and(|f| f.len() > 4 && f.ends_with(".mp3")) && p.next() == Some("say")
    })
}

/// s16le 單聲道 → `n` 條聲波的高度（0–1，最大聲的那條是 1；整段沒聲音全是 0）
pub fn bars(pcm: &[u8], n: usize) -> Vec<f32> {
    let s = pcm.as_chunks::<2>().0;
    let mut out: Vec<f32> = (0..n)
        .map(|i| {
            let part = &s[i * s.len() / n..(i + 1) * s.len() / n];
            let top = part.iter().map(|&b| i16::from_le_bytes(b).unsigned_abs());
            top.max().unwrap_or(0) as f32
        })
        .collect();
    let top = out.iter().copied().fold(0., f32::max);
    if top > 0. {
        out.iter_mut().for_each(|b| *b /= top);
    }
    out
}

/// 從 `at`（0–1）開始播要從第幾個 byte 起：對齊 s16，不會切在一個樣本中間
pub fn byte_at(len: usize, at: f32) -> usize {
    ((len / 2) as f64 * at.clamp(0., 1.) as f64) as usize * 2
}

/// 拿檔、解碼、切段：（取樣率, 單聲道 s16le 位元組，直接能播不用再複製）。背景執行緒叫
pub fn clip(api: &Client, c: &Clip) -> Result<(u32, Vec<u8>)> {
    let resp = api.get(&c.path, &[])?;
    let mut bytes = Vec::new();
    copy_limited(resp, &mut bytes, MAX_BYTES)?;
    decode(bytes, c.from, c.to).map_err(ApiError::Parse)
}

/// mp3 → 單聲道 s16le，只留 from..to 秒（to 沒給到檔尾，最多 [`MAX_SECS`]）
pub fn decode(
    bytes: Vec<u8>,
    from: f64,
    to: Option<f64>,
) -> std::result::Result<(u32, Vec<u8>), String> {
    let mss = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
    let mut hint = Hint::new();
    hint.with_extension("mp3");
    let mut fmt = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("認不得這個音檔：{e}"))?
        .format;
    let track = fmt.default_track().ok_or("音檔裡沒有聲音")?;
    let id = track.id;
    let mut dec = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("解不了這個音檔：{e}"))?;
    let to = to.unwrap_or(f64::INFINITY).min(from + MAX_SECS);
    let (mut rate, mut done, mut out) = (0u32, 0u64, Vec::new());
    let mut buf: Option<SampleBuffer<i16>> = None;
    loop {
        let pkt = match fmt.next_packet() {
            Ok(p) => p,
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(format!("音檔讀到一半壞了：{e}")),
        };
        if pkt.track_id() != id {
            continue;
        }
        let audio = match dec.decode(&pkt) {
            Ok(a) => a,
            Err(SymError::DecodeError(_)) => continue, // 壞一格跳過，跟瀏覽器一樣
            Err(e) => return Err(format!("解不了這個音檔：{e}")),
        };
        let spec = *audio.spec();
        rate = spec.rate;
        let ch = spec.channels.count().max(1);
        let b = buf.get_or_insert_with(|| SampleBuffer::new(audio.capacity() as u64, spec));
        if b.capacity() < audio.capacity() * ch {
            *b = SampleBuffer::new(audio.capacity() as u64, spec);
        }
        b.copy_interleaved_ref(audio);
        let (a, z) = ((from * rate as f64) as u64, (to * rate as f64) as u64);
        for f in b.samples().chunks(ch) {
            if done >= z {
                return Ok((rate, out));
            }
            if done >= a {
                let s = (f.iter().map(|&s| s as i32).sum::<i32>() / ch as i32) as i16;
                out.extend_from_slice(&s.to_le_bytes());
            }
            done += 1;
        }
    }
    if rate == 0 {
        return Err("音檔裡沒有聲音".into());
    }
    Ok((rate, out))
}

/// `%E8%B2%A1` 這類解回字；不是合法 UTF-8 是 None
pub(crate) fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 念字連結_解回字_空的太長的有控制字元的不收() {
        assert_eq!(say_text("say:look%20up").as_deref(), Some("look up"));
        assert_eq!(say_text("say:%E6%97%A9").as_deref(), Some("早"));
        for bad in [
            "say:",
            "say:%20",
            "say:a%0Ab",
            "audio:/static/a.mp3",
            "say:%FF",
        ] {
            assert_eq!(say_text(bad), None, "{bad}");
        }
        assert_eq!(say_text(&format!("say:{}", "a".repeat(61))), None);
        assert!(parse("say:go").is_none());
    }

    #[test]
    fn 連結_只收站內兩個資料夾_片段切成秒() {
        let c = parse("audio:/wiki/財經/say/t-1-2.mp3#t=1.5,2").unwrap();
        assert_eq!(
            c,
            Clip {
                path: "/wiki/%E8%B2%A1%E7%B6%93/say/t-1-2.mp3".into(),
                from: 1.5,
                to: Some(2.0)
            }
        );
        // Android 給的是百分比編碼過的
        assert_eq!(
            parse("audio:/wiki/%E8%B2%A1%E7%B6%93/say/t-1-2.mp3#t=1.5,2").unwrap(),
            c
        );
        assert_eq!(parse("audio:/static/a.mp3").unwrap().to, None);
        assert_eq!(parse("audio:/static/a.mp3#t=3").unwrap().from, 3.0);
        // 迄比起早、NaN 不算
        assert_eq!(parse("audio:/static/a.mp3#t=3,1").unwrap().to, None);
        assert_eq!(parse("audio:/static/a.mp3#t=NaN").unwrap().from, 0.0);
        for bad in [
            "audio:https://e.com/a.mp3",
            "audio://e.com/a.mp3",
            "audio:/api/v1/x",
            "audio:/wiki/../api/x",
            "audio:/wiki/a/%2E%2E/b.mp3",
            "audio:/wiki/a.mp3?x=1",
            "audio:/wiki/%ZZ",
            "wiki:/wiki/a.mp3",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        assert!(linkable("/wiki/a b.mp3#t=1,2"));
        assert!(!linkable("https://e.com/a.mp3"));
        assert!(!linkable("/wiki/a>.mp3"));
    }

    #[test]
    fn 聲波圖_只畫逐句小檔() {
        assert!(is_line("audio:/wiki/英語/say/t-1-2.mp3"));
        assert!(is_line("audio:/static/say/a.mp3#t=1,2"));
        for no in [
            "audio:/wiki/英語/ep1.mp3",
            "audio:/wiki/say/英語/ep1.mp3",
            "audio:/wiki/英語/say/.mp3",
            "say:go",
        ] {
            assert!(!is_line(no), "{no}");
        }
    }

    #[test]
    fn 聲波圖_直條照最大聲的算_樣本比條數少也行() {
        let pcm = |v: &[i16]| -> Vec<u8> { v.iter().flat_map(|s| s.to_le_bytes()).collect() };
        assert_eq!(
            bars(&pcm(&[0, 100, -200, 50, i16::MIN, 0]), 3),
            [100. / 32768., 200. / 32768., 1.]
        );
        assert_eq!(bars(&pcm(&[0, 0]), 2), [0., 0.]);
        assert_eq!(bars(&pcm(&[7]), 3).len(), 3);
        assert_eq!(bars(&[], 2), [0., 0.]);
        assert_eq!(byte_at(10, 0.5), 4);
        assert_eq!((byte_at(10, -1.), byte_at(10, 2.)), (0, 10));
    }

    #[test]
    fn 壞檔回錯不當掉() {
        assert!(decode(b"not an mp3".to_vec(), 0.0, None).is_err());
        assert!(decode(Vec::new(), 0.0, None).is_err());
    }
}
