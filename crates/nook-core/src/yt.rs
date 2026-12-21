//! 影片頁除了影片還要的：進度條預覽小圖在哪（背光跟著影片換色）、字幕（玻璃字卡）。
//! 同 Herdr 熱門面板 fetch.js 的 askPlayer：照 YouTube Android app 的方式問一次
//! （網頁版的字幕網址要一個腳本做不出來的 token）。
//! 這裡的連線跟 Nook 後端的分開：只連 www.youtube.com、不帶任何金鑰、不跟轉址、回應有大小上限；
//! 拿到的網址核過開頭才用。

use crate::api::{ApiError, Result};
use crate::trend::video_id_ok;
use serde::Serialize;
use serde_json::{json, Value};
use std::time::Duration;

const PLAYER: &str = "https://www.youtube.com/youtubei/v1/player?prettyPrint=false";
const CAPTIONS: &str = "https://www.youtube.com/api/timedtext?";
const BOARDS: &str = "https://i.ytimg.com/sb/";
const UA: &str = "com.google.android.youtube/20.10.38 (Linux; U; Android 14) gzip";
/// 一份回應最多讀這麼多（player 平常 150–300 KB，兩小時的字幕不到 1 MB）
const MAX_BODY: u64 = 4 << 20;
/// 字幕最多幾句、一句最多幾字：超過的不要，不塞爆頁面
const MAX_LINES: usize = 20_000;
const MAX_LINE: usize = 500;

/// 一支影片的預覽小圖：每 `ms` 毫秒一格，一張大圖 `cols`×`rows` 格
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Board {
    /// 大圖網址，`$M` 換成第幾張（頁面換）
    pub url: String,
    pub w: u32,
    pub h: u32,
    pub count: u32,
    pub cols: u32,
    pub rows: u32,
    pub ms: u32,
}

/// 影片頁要的；沒有預覽小圖就用縮圖，沒有字幕字卡只放標題
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Extra {
    pub board: Option<Board>,
    /// （開始 ms、長度 ms、文字）
    pub cap: Vec<(u64, u64, String)>,
}

/// YouTube 的 storyboard spec：`base|寬#高#張數#欄#列#間隔ms#名稱#sigh|…`，第 i 段是層 `$L`＝i
/// （同 yt-dlp 的 _extract_storyboard）。用 160 寬那層，沒有就最後一層。
/// 網址只准 i.ytimg.com/sb/ 底下、只有網址的字（會放進 CSS 的 url("…")）
pub fn board(spec: &str) -> Option<Board> {
    let mut parts = spec.split('|');
    let base = parts.next()?;
    let levels: Vec<&str> = parts.collect();
    let at = levels
        .iter()
        .position(|l| l.starts_with("160#"))
        .or(levels.len().checked_sub(1))?;
    let f: Vec<&str> = levels[at].split('#').collect();
    let [w, h, count, cols, rows, ms, name, sigh] = f[..] else {
        return None;
    };
    let n = |s: &str| s.parse::<u32>().ok().filter(|n| (1..1_000_000).contains(n));
    let sep = if base.contains('?') { '&' } else { '?' };
    let url = format!(
        "{}{sep}sigh={sigh}",
        base.replace("$L", &at.to_string()).replace("$N", name)
    );
    let clean = |c: u8| c.is_ascii_alphanumeric() || b"-._~:/?&=$%+,".contains(&c);
    (url.starts_with(BOARDS) && !url.contains("..") && url.bytes().all(clean)).then_some(Board {
        url,
        w: n(w)?,
        h: n(h)?,
        count: n(count)?,
        cols: n(cols)?,
        rows: n(rows)?,
        ms: n(ms)?,
    })
}

/// 用哪條字幕（網址，依序試到有字的）：繁中的；沒有就請 YouTube 把中文、英文、第一條翻成繁中，再不行照原文
fn tracks(player: &Value) -> Vec<String> {
    let list: Vec<(&str, &str)> = player
        .pointer("/captions/playerCaptionsTracklistRenderer/captionTracks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|t| {
            Some((
                t.get("languageCode")?.as_str()?,
                t.get("baseUrl")?.as_str()?,
            ))
        })
        .filter(|(_, u)| u.starts_with(CAPTIONS))
        .collect();
    let find = |ok: &dyn Fn(&str) -> bool| list.iter().find(|(l, _)| ok(l)).map(|(_, u)| *u);
    let json3 = |u: &str| {
        let kept: Vec<&str> = u.split('&').filter(|p| !p.starts_with("fmt=")).collect();
        format!("{}&fmt=json3", kept.join("&"))
    };
    if let Some(u) = find(&|l| {
        ["zh-TW", "zh-Hant", "zh-HK"]
            .iter()
            .any(|p| l.starts_with(p))
    }) {
        return vec![json3(u)];
    }
    find(&|l| l.starts_with("zh"))
        .or_else(|| find(&|l| l == "en"))
        .or(list.first().map(|(_, u)| *u))
        .map(|u| vec![format!("{}&tlang=zh-Hant", json3(u)), json3(u)])
        .unwrap_or_default()
}

/// json3 字幕：沒字的（換行、音樂的空段）跳過，空白併成一個
fn lines(v: &Value) -> Vec<(u64, u64, String)> {
    let ms = |e: &Value, k: &str| e.get(k).and_then(Value::as_u64).unwrap_or(0);
    v.get("events")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let text: String = e
                .get("segs")?
                .as_array()?
                .iter()
                .filter_map(|s| s.get("utf8")?.as_str())
                .collect();
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let text: String = text.chars().take(MAX_LINE).collect();
            (!text.is_empty()).then(|| (ms(e, "tStartMs"), ms(e, "dDurationMs"), text))
        })
        .take(MAX_LINES)
        .collect()
}

/// 問「這段在講什麼」時帶的字幕：播到 `t` 秒前後各一分鐘（跟後端給影音頁的一樣長）
pub fn near(cap: &[(u64, u64, String)], t: i64) -> Option<String> {
    let (from, to) = (t.max(0) as u64 * 1000, t.max(0) as u64 * 1000 + 60_000);
    let s: Vec<&str> = cap
        .iter()
        .filter(|(at, len, _)| at + len + 60_000 >= from && *at <= to)
        .map(|x| x.2.as_str())
        .collect();
    (!s.is_empty()).then(|| s.join(" "))
}

/// 整份字幕給 Natasha 整理：每半分鐘標一次時間。超過 `max` 字就停在整句，第二個是停在第幾秒
pub fn transcript(cap: &[(u64, u64, String)], max: usize) -> (String, Option<u64>) {
    let (mut out, mut n, mut mark) = (String::new(), 0, None);
    for (at, _, text) in cap {
        let s = at / 1000;
        let mut line = String::new();
        if mark.is_none_or(|m| s >= m + 30) {
            mark = Some(s);
            line = format!("\n{:02}:{:02}", s / 60, s % 60);
        }
        line.push(' ');
        line.push_str(text);
        n += line.chars().count();
        if n > max {
            return (out.trim().into(), Some(s));
        }
        out.push_str(&line);
    }
    (out.trim().into(), None)
}

/// 問 YouTube 一支影片的預覽小圖和字幕。被擋（429、要登入）是錯誤；字幕拿不到只是沒有字幕
pub fn extra(id: &str) -> Result<Extra> {
    if !video_id_ok(id) {
        return Err(ApiError::Parse("影片 id 不對".into()));
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .user_agent(UA)
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .into();
    let player: Value = agent
        .post(PLAYER)
        .send_json(json!({
            "context": { "client": { "clientName": "ANDROID", "clientVersion": "20.10.38",
                "androidSdkVersion": 34, "hl": "zh-TW", "gl": "TW" } },
            "videoId": id
        }))?
        .body_mut()
        .with_config()
        .limit(MAX_BODY)
        .read_json()?;
    let status = player.pointer("/playabilityStatus/status");
    if let Some(s) = status.and_then(Value::as_str).filter(|s| *s != "OK") {
        return Err(ApiError::Parse(format!("YouTube 說 {s}")));
    }
    let cap = tracks(&player)
        .iter()
        .filter_map(|u| {
            let v: Value = agent
                .get(u)
                .call()
                .ok()?
                .body_mut()
                .with_config()
                .limit(MAX_BODY)
                .read_json()
                .ok()?;
            Some(lines(&v)).filter(|l| !l.is_empty())
        })
        .next()
        .unwrap_or_default();
    Ok(Extra {
        board: player
            .pointer("/storyboards/playerStoryboardSpecRenderer/spec")
            .and_then(Value::as_str)
            .and_then(board),
        cap,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcript_marks_time_and_stops_at_a_whole_line() {
        let cap: Vec<_> = (0..4u64)
            .map(|i| (i * 20_000, 5_000, "字".repeat(5)))
            .collect();
        let w = "字".repeat(5);
        let all = format!("00:00 {w} {w}\n00:40 {w} {w}");
        assert_eq!(transcript(&cap, 1000), (all, None));
        assert_eq!(transcript(&cap, 20), (format!("00:00 {w} {w}"), Some(40)));
        assert_eq!(transcript(&[], 20), (String::new(), None));
    }

    #[test]
    fn near_takes_a_minute_each_side() {
        let cap: Vec<_> = (0..10u64)
            .map(|i| (i * 30_000, 5_000, i.to_string()))
            .collect();
        assert_eq!(near(&cap, 150).as_deref(), Some("3 4 5 6 7"));
        assert_eq!(near(&cap, 0).as_deref(), Some("0 1 2"));
        assert_eq!(near(&cap, 9999), None);
        assert_eq!(near(&[], 0), None);
    }

    #[test]
    fn board_spec() {
        let base = "https://i.ytimg.com/sb/abc_DEF-123/storyboard3_L$L/$N.jpg?sqp=-oa==";
        let spec = format!("{base}|48#27#100#10#10#0#default#rs$A|160#90#113#5#5#10000#M$M#rs$B-_|320#180#9#3#3#10000#M$M#rs$C");
        let b = board(&spec).unwrap();
        assert_eq!(
            b.url,
            "https://i.ytimg.com/sb/abc_DEF-123/storyboard3_L1/M$M.jpg?sqp=-oa==&sigh=rs$B-_"
        );
        assert_eq!(
            (b.w, b.h, b.count, b.cols, b.rows, b.ms),
            (160, 90, 113, 5, 5, 10000)
        );
        // 沒有 160 那層用最後一層；間隔 0（只有一張圖）不能跟著影片，不要
        assert_eq!(
            board(&format!("{base}|48#27#9#3#3#500#M$M#s")).unwrap().w,
            48
        );
        for bad in [
            "".to_owned(),
            base.to_owned(),
            format!("{base}|160#90#113#5#5#0#default#s"),
            format!("{base}|160#90#113#5#5#10000#M$M"),
            spec.replace("i.ytimg.com", "i.ytimg.com.evil.com"),
            spec.replace("https", "http"),
            spec.replace("/sb/", "/sb/../"),
            spec.replace("$B", "\");x:url(\""),
        ] {
            assert_eq!(board(&bad), None, "{bad}");
        }
    }

    #[test]
    fn caption_tracks_and_lines() {
        let p = |ts: &[(&str, &str)]| {
            let t: Vec<_> = ts
                .iter()
                .map(|(l, u)| json!({"languageCode": l, "baseUrl": u}))
                .collect();
            json!({"captions": {"playerCaptionsTracklistRenderer": {"captionTracks": t}}})
        };
        let u = "https://www.youtube.com/api/timedtext?v=1&fmt=srv3&lang=x";
        let plain = "https://www.youtube.com/api/timedtext?v=1&lang=x&fmt=json3";
        assert_eq!(tracks(&p(&[("en", u), ("zh-TW", u)])), [plain]);
        assert_eq!(
            tracks(&p(&[
                ("ja", "https://www.youtube.com/api/timedtext?no"),
                ("en", u)
            ])),
            [format!("{plain}&tlang=zh-Hant"), plain.to_owned()]
        );
        // 不是 YouTube 字幕的網址一律不連
        assert!(tracks(&p(&[("zh-TW", "https://evil.com/api/timedtext?v=1")])).is_empty());
        assert!(tracks(&json!({})).is_empty());

        let v = json!({"events": [
            {"tStartMs": 0, "dDurationMs": 10},
            {"tStartMs": 1200, "dDurationMs": 800, "segs": [{"utf8": "你好"}, {"utf8": "\n 世界 "}]},
            {"tStartMs": 2000, "segs": [{"utf8": "\n"}]}
        ]});
        assert_eq!(lines(&v), [(1200, 800, "你好 世界".to_owned())]);
    }

    /// 真的問 YouTube：手動跑 `cargo test -p nook-core real_youtube -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_youtube() {
        let e = extra("aircAruvnKk").unwrap();
        println!("{:?} {} {:?}", e.board, e.cap.len(), e.cap.first());
        assert!(e.board.is_some() && e.cap.len() > 10);
    }
}
