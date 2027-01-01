//! 圖書館「立即找書」。三端和夜間共用一輪，只有使用者按下才能發送。

use crate::api::{check_detail, utc_now, ApiError, Client, Result};
use crate::trend::{iso_ms, stamp};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const PATH: &str = "/knowledge/library/curation-status";
const LIMITS: &str =
    "保留 4 次給單本下載。每天可按 3 次，間隔 1 小時，排入後即使額度不足也算一次。";

#[derive(Serialize)]
pub struct Panel {
    pub words: String,
    pub note: String,
    pub enabled: bool,
    pub show_button: bool,
    pub poll_ms: u64,
}

impl Panel {
    pub fn sending(&mut self) {
        self.words = "正在送出找書要求…".into();
        self.enabled = false;
        self.poll_ms = 0;
    }
}

fn manual_note(v: &Value) -> String {
    // 夜間和手動的選書規則可能不同，舊版服務沒有回傳手動模式。
    let rule = if v["manual_score_only"].as_bool() == Some(true) {
        "依分數由高到低下載 40 分以上的書，不逐本核對授權或版本。"
    } else {
        "只自動下載已核准版本。"
    };
    match v["daily_attempt_limit"].as_u64() {
        Some(n) if n > 0 => format!("{rule}與夜間共用額度，每天最多試 {n} 次，{LIMITS}"),
        _ => format!("{rule}與夜間共用額度，{LIMITS}"),
    }
}

fn reason(code: &str) -> &'static str {
    match code {
        "busy" => "已有一輪排隊或執行中",
        "source" => "請到「書架 → 找書」切換成 Z-Library",
        "cooldown" => "兩次立即找書需間隔 1 小時",
        "daily_limit" => "今天已排入 3 次立即找書",
        "completed" => "已完成",
        "no_keywords" => "沒有搜尋關鍵字",
        "no_candidates" => "沒有新候選",
        "no_books_selected" => "沒有符合條件的書",
        "awaiting_scores" => "這輪已結束，候選等待評分",
        "rights_unconfirmed" => "未確認版本授權",
        "file_mismatch" => "檔案與核准版本不符",
        "login_required" => "請先登入找書服務",
        "challenge" => "需要真人驗證",
        "quota_unknown" => "查不到下載額度",
        "quota_exhausted" => "下載額度已用完",
        "manual_reserve" => "保留手動下載額度",
        "nightly_cap" | "cap_reached" | "budget_exhausted" => "已達自動下載上限",
        "yield_to_user" => "暫停讓你先下載",
        "consecutive_failures" => "連續失敗，已停止",
        "search_failed" => "搜尋失敗",
        "failed" => "這輪找書失敗",
        "unavailable" => "找書服務暫時無法使用",
        _ => "請重新整理查看找書狀態",
    }
}

// 外站書名、帳號與原始錯誤不能混入狀態列。缺數字留空，不把未知顯示為零。
fn describe(run: &Value, active: bool) -> String {
    let mut parts = Vec::new();
    if let Ok(s) = crate::anna::Source::deserialize(&run["source"]) {
        parts.push(s.name().to_string());
    }
    if let Some(time) = ["run_at", "started_at", "queued_at"]
        .iter()
        .find_map(|key| run[*key].as_str().and_then(iso_ms))
    {
        parts.push(stamp(time, iso_ms(&utc_now()).unwrap_or(time), 480));
    }
    if active {
        parts.push(
            match run["stage"].as_str() {
                Some("queued") => "排隊中",
                Some("searching") => "搜尋中",
                Some("downloading") => "下載中",
                _ => "處理中",
            }
            .into(),
        );
    } else {
        parts.push("上一輪".into());
        if let Some(code) = run["stop_reason"].as_str() {
            parts.push(reason(code).into());
        }
    }
    for (key, label, unit) in [
        ("searched_keywords", "關鍵字", "個"),
        ("candidates_found", "候選", "筆"),
        ("download_attempts", "嘗試下載", "次"),
        ("auto_downloaded", "新增", "本"),
        ("failed", "失敗", "次"),
    ] {
        if let Some(n) = run[key].as_u64() {
            parts.push(format!("{label} {n} {unit}"));
        }
    }
    parts.join(" · ")
}

fn status(v: &Value) -> Option<Panel> {
    if !v["can_start"].as_bool()? {
        return None;
    }
    let current = v.get("current")?;
    let blocked = v.get("blocked")?;
    if current.is_object() {
        return Some(Panel {
            words: describe(current, true),
            note: manual_note(v),
            enabled: false,
            show_button: true,
            poll_ms: 5000,
        });
    }
    if !current.is_null() {
        return None;
    }
    let mut words = Vec::new();
    if !blocked.is_null() {
        words.push(reason(blocked.as_str()?).to_owned());
    }
    if v["last_run_stats"].is_object() {
        words.push(describe(&v["last_run_stats"], false));
    }
    Some(Panel {
        words: words.join("　"),
        note: manual_note(v),
        enabled: blocked.is_null(),
        show_button: true,
        poll_ms: match blocked.as_str() {
            Some("busy") => 5000,
            Some("cooldown" | "daily_limit") => 60000,
            _ => 0,
        },
    })
}

impl Client {
    fn start_curation(&self) -> Result<Panel> {
        let resp = self
            .agent()
            .post(self.url(PATH))
            .header("Authorization", self.bearer()?)
            .config()
            .max_redirects(0)
            .max_redirects_will_error(false)
            .build()
            .send_empty()?;
        let mut resp = check_detail(resp)?;
        if resp.status().as_u16() != 202 {
            return Err(ApiError::Http(resp.status().as_u16()));
        }
        let run: Value = resp.body_mut().read_json()?;
        Ok(Panel {
            words: describe(&run, true),
            note: manual_note(&run),
            enabled: false,
            show_button: true,
            poll_ms: 1500,
        })
    }

    /// start 只由按鈕傳 true。寫入結果不明時，下一次只讀狀態。
    pub fn curation(&self, start: bool) -> Option<Panel> {
        let result = if start {
            self.start_curation().map(Some)
        } else {
            self.get_json(PATH, &[]).map(|v| status(&v))
        };
        let text = match result {
            Ok(panel) => return panel,
            Err(ApiError::Unauthorized | ApiError::Http(403 | 404)) => return None,
            Err(ApiError::Refused(409 | 429, code)) => reason(&code),
            Err(ApiError::Http(503)) => "找書服務暫時無法使用",
            Err(_) if start => "還無法確認是否排入，正在查詢",
            Err(_) => "暫時查不到找書狀態，請重新整理",
        };
        Some(Panel {
            words: text.into(),
            note: LIMITS.into(),
            enabled: false,
            show_button: start,
            poll_ms: if start { 2500 } else { 0 },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tests::{client, reply, serve_many};
    use serde_json::json;

    #[test]
    fn 立即找書顯示服務回報的共用上限() {
        let mut data =
            json!({"can_start":true,"current":null,"blocked":null,"manual_score_only":true});
        for limit in [146, 46] {
            data["daily_attempt_limit"] = json!(limit);
            let mut p = status(&data).unwrap();
            p.sending();
            assert!(p.note.contains(&format!("每天最多試 {limit} 次")));
            assert!(p.note.contains("保留 4 次"));
        }
        for limit in [Value::Null, json!(0), json!("146"), json!(-1)] {
            data["daily_attempt_limit"] = limit;
            let p = status(&data).unwrap();
            assert!(!p.note.contains("每天最多試") && !p.note.contains("46 次"));
            assert!(p.note.contains("共用") && p.enabled);
        }
    }

    #[test]
    fn 立即找書說明只看本人按鈕的模式() {
        let mut data = json!({"can_start":true,"current":null,"blocked":null,"score_only":true});
        for mode in [Value::Null, json!(false), json!("true")] {
            data["manual_score_only"] = mode;
            assert!(status(&data).unwrap().note.contains("已核准版本"));
        }
        data["manual_score_only"] = json!(true);
        for current in [Value::Null, json!({"stage":"queued"})] {
            data["current"] = current;
            let mut panel = status(&data).unwrap();
            panel.sending();
            assert!(!panel.enabled);
            let view = serde_json::to_value(panel).unwrap();
            let note = view["note"].as_str().unwrap();
            assert!(note.contains("40 分以上") && note.ends_with(LIMITS));
            assert!(!note.contains("已核准版本"));
        }
    }

    #[test]
    fn 只有明確可用才能啟動() {
        for v in [
            json!({}),
            json!({"can_start":false}),
            json!({"can_start":true}),
        ] {
            assert!(status(&v).is_none());
        }
        let mut data = json!({"can_start":true, "blocked":null, "current":null});
        assert!(status(&data).unwrap().enabled);
        for code in ["source", "cooldown", "daily_limit", "busy", "account-data"] {
            data["blocked"] = json!(code);
            let p = status(&data).unwrap();
            assert!(!p.enabled && !p.words.contains("account-data"));
        }
    }

    #[test]
    fn 下載中及額度保留不顯示外部錯誤() {
        let mut v = json!({"can_start":true,"blocked":null,"current":{"source":"zlib","stage":"downloading","download_attempts":3,"auto_downloaded":2}});
        let p = status(&v).unwrap();
        assert!(
            p.words.contains("下載中")
                && p.words.contains("嘗試下載 3 次")
                && p.words.contains("新增 2 本")
        );
        assert!(!p.enabled);
        v["current"] = Value::Null;
        v["last_run_stats"] =
            json!({"stop_reason":"manual_reserve","error":"private","auto_downloaded":0});
        let p = status(&v).unwrap();
        assert!(
            p.words.contains("保留手動下載額度") && !p.words.contains("private") && p.poll_ms == 0
        );
    }

    #[test]
    fn 有工作時只看本輪_待評是終態() {
        let mut data = json!({"can_start":true, "blocked":"busy",
          "current":{"source":"zlib","stage":"searching","queued_at":"2027-01-01T11:00:00+00:00","candidates_found":null},
          "last_run_stats":{"source":"anna","run_at":"2027-01-01T03:24:00+08:00","candidates_found":400,"auto_downloaded":0,"stop_reason":"awaiting_scores"}});
        let p = status(&data).unwrap();
        assert!(!p.enabled && p.poll_ms > 0);
        assert!(
            p.words.contains("Z-Library")
                && p.words.contains("19:00")
                && p.words.contains("搜尋中")
        );
        assert!(!p.words.contains("候選") && !p.words.contains("400"));
        data["current"] = json!(null);
        data["blocked"] = json!("cooldown");
        let p = status(&data).unwrap();
        assert!(!p.enabled && p.words.contains("400") && p.words.contains("新增 0 本"));
        assert!(
            p.words.contains("等待評分") && p.words.contains("小時") && p.words.contains("Anna")
        );
    }

    #[test]
    fn 只在點擊送一次空請求_逾時和退回不重送() {
        let (base, h) = serve_many(vec![
            reply(
                "202 Accepted",
                "",
                br#"{"source":"zlib","stage":"queued","manual_score_only":true,"daily_attempt_limit":146}"#,
            ),
            reply(
                "200 OK",
                "",
                br#"{"can_start":true,"blocked":null,"current":null}"#,
            ),
            reply("409 Conflict", "", br#"{"detail":"source"}"#),
            reply("429 Too Many Requests", "", br#"{"detail":"daily_limit"}"#),
            reply("403 Forbidden", "", b""),
            reply("404 Not Found", "", b""),
            vec![],
        ]);
        let c = client(&base);
        let p = c.curation(true).unwrap();
        assert!(!p.enabled && p.poll_ms > 0 && p.words.contains("排隊"));
        assert!(p.note.contains("40 分以上") && p.note.contains("每天最多試 146 次"));
        let old = c.curation(false).unwrap();
        assert!(old.enabled && old.note.contains("已核准版本"));
        assert!(!old.note.contains("46 次"));
        assert!(c.curation(true).unwrap().words.contains("Z-Library"));
        assert!(c.curation(true).unwrap().words.contains("3 次"));
        assert!(c.curation(true).is_none() && c.curation(false).is_none());
        let p = c.curation(true).unwrap();
        assert!(!p.enabled && p.poll_ms > 0 && p.words.contains("確認"));
        let requests = h.join().unwrap();
        for (i, r) in requests.iter().enumerate() {
            let method = if i == 1 || i == 5 { "get" } else { "post" };
            assert!(r.starts_with(&format!("{method} /knowledge/library/curation-status ")));
            assert!(!r.contains("{}") && !r.contains("content-length: 2"));
        }
    }
}
