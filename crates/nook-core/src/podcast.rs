//! 播客來源設定（網頁影音頁的齒輪 PodcastSourcesDialog）：清單、開關、每次抓幾集。
//! 打網頁同一組 `/knowledge/podcast_sources…`（寫入只給管理員）；新增、刪除、立刻收集不開給 App 的金鑰（#5935），到網頁做。
//! 狀態文字照網頁 podcastSourceStatus.ts，桌面和 Android 共用。

use serde::{Deserialize, Serialize};

use crate::api::{check_detail, ApiError, Client, Result};
use crate::media::NO_RIGHT;

/// 收集一次的結果（`last_result`）；沒回報的數字是 None，跟 0 不一樣
#[derive(Debug, Clone, Default, Deserialize)]
pub struct RunResult {
    #[serde(default)]
    pub inserted: Option<i64>,
    #[serde(default)]
    pub updated: Option<i64>,
    #[serde(default)]
    pub errors: Vec<String>,
}

/// 一個播客來源（後端 `_serialize_podcast_source`；只收畫面用得到的）
#[derive(Debug, Clone, Deserialize)]
pub struct Source {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub rss_url: String,
    pub enabled: bool,
    pub episode_limit: i64,
    #[serde(default)]
    pub has_ads: bool,
    #[serde(default)]
    pub last_collected_at: Option<String>,
    #[serde(default)]
    pub last_result: Option<RunResult>,
}

/// 狀態那行的顏色：error 用紅字，其他用淡字
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Idle,
    Ok,
    Error,
}

/// 改一個來源：只送有的欄位
#[derive(Debug, Default, Serialize)]
pub struct SourceEdit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episode_limit: Option<i64>,
}

/// 清單底下的說明
pub const FOOTNOTE: &str =
    "每天 09:15 自動收集一次，數字是每次抓幾集。新增、刪除來源和立刻收集，要到網頁做。";

/// `MM/DD HH:MM`：直接切字串不換時區（後端存的就是台北時間、沒帶時區，同網頁）
pub fn format_collected_at(iso: Option<&str>) -> String {
    let Some(s) = iso.filter(|s| !s.is_empty()) else {
        return String::new();
    };
    let b = s.as_bytes();
    let digits = |r: std::ops::Range<usize>| {
        b.get(r.clone())
            .is_some_and(|x| x.iter().all(u8::is_ascii_digit))
    };
    if b.len() >= 16
        && digits(0..4)
        && b[4] == b'-'
        && digits(5..7)
        && b[7] == b'-'
        && digits(8..10)
        && matches!(b[10], b'T' | b' ')
        && digits(11..13)
        && b[13] == b':'
        && digits(14..16)
    {
        format!("{}/{} {}:{}", &s[5..7], &s[8..10], &s[11..13], &s[14..16])
    } else {
        s.to_owned()
    }
}

/// 上次收集那一行：沒收過、有錯（寫第一個）、新增／更新幾集（後端有回報才寫）
pub fn describe_last_run(s: &Source) -> (String, Tone) {
    let when = format_collected_at(s.last_collected_at.as_deref());
    if when.is_empty() {
        return ("尚未收集".into(), Tone::Idle);
    }
    let r = s.last_result.clone().unwrap_or_default();
    if let Some(first) = r.errors.first() {
        return (
            format!("{when} · {} 個錯誤：{first}", r.errors.len()),
            Tone::Error,
        );
    }
    let parts: Vec<String> = [("新增", r.inserted), ("更新", r.updated)]
        .into_iter()
        .filter_map(|(k, n)| n.map(|n| format!("{k} {n}")))
        .collect();
    let text = if parts.is_empty() {
        when
    } else {
        format!("{when} · {}", parts.join(" / "))
    };
    (text, Tone::Ok)
}

/// 沒改成那行：後端有寫原因就照原話，沒有就不假裝知道原因
pub fn describe_failure(e: &ApiError) -> String {
    match e {
        ApiError::Refused(_, d) => d.clone(),
        ApiError::Http(403) => NO_RIGHT.to_owned(),
        _ => "沒改成，請稍後再試".to_owned(),
    }
}

/// 每次最多抓幾集：後端新增和 PATCH 都收 1–30，超出回 422（#5935）
pub const MAX_LIMIT: i64 = 30;

/// 每次抓幾集的輸入：整數、1–MAX_LIMIT、跟現在不一樣才送；其他回 None（輸入框彈回原值）
pub fn parse_limit(draft: &str, current: i64) -> Option<i64> {
    let n: i64 = draft.trim().parse().ok()?;
    ((1..=MAX_LIMIT).contains(&n) && n != current).then_some(n)
}

impl Client {
    /// 全部來源（開著的在前）
    pub fn podcast_sources(&self) -> Result<Vec<Source>> {
        self.get_json("/knowledge/podcast_sources", &[])
    }

    pub fn podcast_edit(&self, id: i64, e: &SourceEdit) -> Result<()> {
        let resp = self
            .agent()
            .patch(self.url(&format!("/knowledge/podcast_sources/{id}")))
            .header("Authorization", self.bearer()?)
            .send_json(e)?;
        check_detail(resp).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(at: Option<&str>, r: Option<&str>) -> Source {
        let mut v = serde_json::json!({"id":1,"source_key":"k","name":"N","rss_url":"https://x/f","category":null,
            "enabled":true,"translate_zh":true,"episode_limit":3,"has_ads":false,"last_collected_at":at});
        v["last_result"] = r.map_or(serde_json::Value::Null, |r| {
            serde_json::from_str(r).unwrap()
        });
        serde_json::from_value(v).unwrap()
    }

    // 同網頁 podcastSourceStatus.test.ts
    #[test]
    fn 收集時間直接切字串() {
        assert_eq!(
            format_collected_at(Some("2026-04-03T09:15:42.123")),
            "04/03 09:15"
        );
        assert_eq!(
            format_collected_at(Some("2026-04-03 09:15:00")),
            "04/03 09:15"
        );
        assert_eq!(format_collected_at(None), "");
        assert_eq!(format_collected_at(Some("")), "");
        assert_eq!(format_collected_at(Some("昨天")), "昨天");
        assert_eq!(format_collected_at(Some("2026-04-03")), "2026-04-03");
    }

    #[test]
    fn 上次收集那行() {
        assert_eq!(
            describe_last_run(&src(None, None)),
            ("尚未收集".into(), Tone::Idle)
        );
        let at = Some("2026-04-03T09:15:00");
        assert_eq!(
            describe_last_run(&src(at, Some(r#"{"inserted":2,"updated":0,"skipped":5}"#))),
            ("04/03 09:15 · 新增 2 / 更新 0".into(), Tone::Ok)
        );
        // 沒回報的數字不寫（跟 0 不一樣）
        assert_eq!(
            describe_last_run(&src(at, Some(r#"{"inserted":1}"#))),
            ("04/03 09:15 · 新增 1".into(), Tone::Ok)
        );
        assert_eq!(
            describe_last_run(&src(at, None)),
            ("04/03 09:15".into(), Tone::Ok)
        );
        assert_eq!(
            describe_last_run(&src(
                at,
                Some(r#"{"inserted":3,"errors":["timeout","404"]}"#)
            )),
            ("04/03 09:15 · 2 個錯誤：timeout".into(), Tone::Error)
        );
    }

    #[test]
    fn 失敗照後端原話() {
        let gone = ApiError::Refused(404, "Podcast source not found".into());
        assert_eq!(describe_failure(&gone), "Podcast source not found");
        assert_eq!(describe_failure(&ApiError::Http(403)), NO_RIGHT);
        assert_eq!(describe_failure(&ApiError::Http(500)), "沒改成，請稍後再試");
    }

    #[test]
    fn 集數輸入() {
        assert_eq!(parse_limit("5", 3), Some(5));
        assert_eq!(parse_limit(" 12 ", 3), Some(12));
        assert_eq!(parse_limit("30", 3), Some(30));
        for bad in ["3", "0", "-1", "31", "1000", "1.5", "", "abc"] {
            assert_eq!(parse_limit(bad, 3), None, "{bad}");
        }
    }

    #[test]
    fn 只送有的欄位() {
        let e = serde_json::to_value(SourceEdit {
            enabled: Some(false),
            episode_limit: None,
        })
        .unwrap();
        assert_eq!(e, serde_json::json!({"enabled": false}));
    }
}
