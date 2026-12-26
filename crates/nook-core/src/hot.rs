//! 熱門頁怎麼篩、怎麼分段（同 Herdr 熱門面板的 listHtml），和離線時看的上次那份。
//! 卡片上的字、排列、收藏都在 [`crate::trend`]

use std::collections::HashSet;
use std::path::Path;

use serde_json::Value;

use crate::api::{
    ApiError, Client, SyncItem, TrendList, TrendRow, TrendStatus, TrendTopics, TrendVideos,
};
use crate::trend::{self, Sort};

const OTHER: &str = "其他";

/// 一段：標題（只看一個分類或主題時是空的，chip 已經寫了）和它的卡
pub type Section<'a> = (String, Vec<&'a TrendRow>);

/// 卡片歸哪個分類：沒寫、或不在清單的分類裡的歸「其他」
pub fn cat_of<'a>(list: &TrendList, r: &'a TrendRow) -> &'a str {
    r.cat
        .as_deref()
        .filter(|c| list.cats.iter().any(|x| x == c))
        .unwrap_or(OTHER)
}

/// 「全部」的每一段：我的主題各一段（首頁已經有的卡不重複放），再照分類。沒有卡的也在，呼叫端自己拿掉
fn sections<'a>(list: &'a TrendList, my: &[String]) -> Vec<Section<'a>> {
    let mut seen: HashSet<&str> = list.rows.iter().map(|r| r.topic.as_str()).collect();
    let mut out: Vec<Section> = Vec::new();
    for q in my {
        let rows = list.topics.get(q).into_iter().flatten();
        out.push((q.clone(), rows.filter(|r| seen.insert(&r.topic)).collect()));
    }
    let cats = list.cats.iter().map(String::as_str);
    for c in cats.filter(|c| *c != OTHER).chain([OTHER]) {
        let rows = list.rows.iter().filter(|r| cat_of(list, r) == c).collect();
        out.push((c.to_owned(), rows));
    }
    out
}

/// 選了 pick（`all`、`rising`、`new`、`cat:…`、`topic:…`）又選了站 site（空的是全部）時的每一段，段裡照 by 排。
/// 分類和站可以一起選；沒有卡的段不列
pub fn pick<'a>(
    list: &'a TrendList,
    my: &[String],
    pick: &str,
    site: &str,
    by: Sort,
    now: i64,
) -> Vec<Section<'a>> {
    let one = |rows: Vec<&'a TrendRow>| vec![(String::new(), rows)];
    let mut out = if let Some(q) = pick.strip_prefix("topic:") {
        one(list.topics.get(q).into_iter().flatten().collect())
    } else if let Some(c) = pick.strip_prefix("cat:") {
        one(list.rows.iter().filter(|r| cat_of(list, r) == c).collect())
    } else {
        sections(list, my)
    };
    for (_, rows) in &mut out {
        rows.retain(|r| {
            (site.is_empty() || trend::has_feed(r, site))
                && match pick {
                    "rising" => trend::is_rising(r),
                    "new" => trend::is_new(r, list.since.as_deref(), now),
                    _ => true,
                }
        });
        trend::sort(rows, by);
    }
    out.retain(|s| !s.1.is_empty());
    out
}

/// 來源站和它的數字，後面接誰發的、哪個板（line 沒寫到的）。
/// line 多半已經以站名開頭（「HN 1.2k 分」），那就不再寫一次站名
pub fn site_line(r: &TrendRow) -> String {
    let mut s = match (r.feed.as_deref(), r.line.as_deref()) {
        (Some(f), Some(l)) if l.starts_with(f) => l.to_owned(),
        (f, Some(l)) => format!("{} {l}", f.unwrap_or("跨站")),
        (f, None) => f.unwrap_or("跨站").to_owned(),
    };
    for p in place(r).unwrap_or_default() {
        s.push_str(" · ");
        s.push_str(p);
    }
    s
}

fn why(r: &TrendRow) -> Option<&str> {
    [&r.why, &r.why_spiking]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .find(|w| !w.trim().is_empty())
}

/// 單一站的卡，why 常常只是在哪發的（「C_Chat · b9002052」「@帳號」「r/lego · i.redd.it」「freenet.org」），
/// 不是為什麼在紅：回 line 裡還沒寫的那幾個。是一句話的回 `None`
fn place(r: &TrendRow) -> Option<Vec<&str>> {
    r.feed.as_ref()?;
    let w = why(r)?;
    let had = |p: &str| {
        (r.line.as_deref().unwrap_or_default())
            .split(" · ")
            .any(|x| x == p)
    };
    let parts: Vec<&str> = w.split(" · ").map(str::trim).collect();
    if !(parts.iter()).all(|p| had(p) || p.bytes().all(|c| c.is_ascii_graphic())) {
        return None;
    }
    // Reddit 的圖床網址不用寫
    let n = if w.starts_with("r/") { 1 } else { parts.len() };
    Some(parts.into_iter().take(n).filter(|p| !had(p)).collect())
}

/// 為什麼在紅；只是把標題再講一次的、只寫在哪發的（在 [`site_line`]）不寫
pub fn why_line(r: &TrendRow) -> Option<&str> {
    why(r)
        .filter(|w| !trend::same(w, &r.topic))
        .filter(|_| place(r).is_none())
}

/// 首頁沒有卡時寫為什麼；trends 是 snapshots/trends（last30days 說這一輪沒有夠強的，附最接近的）
pub fn empty_why(trends: &Value) -> String {
    let s = |k: &str| trends.get(k).and_then(Value::as_str);
    if s("outcome") != Some("nothing-solid") {
        return "還沒有熱門：按「現在更新」請家裡的 Mac 抓一輪".into();
    }
    match s("weak_signal").filter(|w| !w.is_empty()) {
        Some(w) => format!("這一輪沒有夠強的熱門（最接近的：{w}）"),
        None => "這一輪沒有夠強的熱門".into(),
    }
}

/// 上次拿到的快照原樣（list、status、feeds、trends、topics、videos、reports、favs），離線時先看這份。
/// 一個檔，放 trend.json 旁邊；登出、過期要刪
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Saved {
    /// 熱門清單（list）拿到的時間（epoch 毫秒）
    #[serde(default)]
    pub at: i64,
    #[serde(default)]
    snaps: serde_json::Map<String, Value>,
}

impl Saved {
    pub const FILE: &'static str = "trend-cache.json";

    /// 讀不到、壞掉都當沒有
    pub fn load(p: &Path) -> Self {
        std::fs::read(p)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// 先寫暫存檔再改名。同步的只存熱門清單用得到的幾種，重點、看過哪些、別的設定不落地（審查和資安審查 bcdf3aa）
    pub fn save(&self, p: &Path) -> std::io::Result<()> {
        let mut v = serde_json::to_value(self)?;
        if let Some(favs) = v.pointer_mut("/snaps/favs").and_then(Value::as_array_mut) {
            favs.retain(|x| match x["kind"].as_str() {
                Some(
                    "fav_card" | "fav_video" | "hot_topic" | "video_topic" | "muted_topic"
                    | "progress",
                ) => true,
                // 背光、字卡開不開
                Some("settings") => x["key"] == "panel",
                _ => false,
            });
        }
        let tmp = p.with_extension("json.part");
        std::fs::write(&tmp, serde_json::to_vec(&v)?)?;
        std::fs::rename(&tmp, p)
    }

    /// 刪掉存檔（寫到一半的暫存檔也刪）；本來就沒有不算錯
    pub fn forget(p: &Path) -> std::io::Result<()> {
        for f in [p.with_extension("json.part"), p.to_owned()] {
            match std::fs::remove_file(f) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }

    /// 換上剛拿到的一份。trends 有好幾 MB，只留畫面要的那幾欄
    pub fn set(&mut self, name: &str, mut v: Value, now: i64) {
        if let (Some(o), "trends") = (v.as_object_mut(), name) {
            o.retain(|k, _| matches!(k.as_str(), "source_status" | "outcome" | "weak_signal"));
        }
        if name == "list" {
            self.at = now;
        }
        self.snaps.insert(name.to_owned(), v);
    }

    /// 收藏、主題、播到哪送成了：離線這份也改，不然下次重新整理沒拿到時會退回舊的
    pub fn sent(&mut self, items: &[SyncItem]) {
        let Some(mut favs) = self.get::<Vec<SyncItem>>("favs") else {
            return;
        };
        for it in items {
            crate::trend::merge(&mut favs, it.clone());
        }
        if let Ok(v) = serde_json::to_value(favs) {
            self.snaps.insert("favs".into(), v);
        }
    }

    /// 那一份的原樣；沒有是 null
    pub fn raw(&self, name: &str) -> &Value {
        self.snaps.get(name).unwrap_or(&Value::Null)
    }

    /// 讀成型別；沒有、格式不對都是 None
    pub fn get<T: serde::de::DeserializeOwned>(&self, name: &str) -> Option<T> {
        serde_json::from_value(self.snaps.get(name)?.clone()).ok()
    }
}

/// 拿一份的原樣（名字見 [`Saved`]）；格式不對的當沒拿到，不換掉上次那份
pub fn fetch(api: &Client, name: &str) -> Result<Value, ApiError> {
    fn checked<T: serde::de::DeserializeOwned>(v: Value) -> Result<Value, ApiError> {
        T::deserialize(&v).map_err(|e| ApiError::Parse(e.to_string()))?;
        Ok(v)
    }
    let json = |e: serde_json::Error| ApiError::Parse(e.to_string());
    match name {
        "reports" => serde_json::to_value(api.trend_reports()?).map_err(json),
        "favs" => serde_json::to_value(api.sync_items()?).map_err(json),
        "list" => checked::<TrendList>(api.trend_snapshot(name)?),
        "status" => checked::<TrendStatus>(api.trend_snapshot(name)?),
        "topics" => checked::<TrendTopics>(api.trend_snapshot(name)?),
        "videos" => checked::<TrendVideos>(api.trend_snapshot(name)?),
        "feeds" => api.trend_feeds(),
        _ => api.trend_snapshot(name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn list() -> TrendList {
        serde_json::from_value(json!({
            "since": "2026-12-01T00:00:00Z", "cats": ["AI", "其他", "股市"],
            "rows": [
                {"topic": "甲", "cat": "AI", "feed": "HN", "rank": 2, "rise": {"by": 50, "from": 10, "hours": 1}},
                {"topic": "乙", "cat": "AI", "feed": "PTT", "rank": 1},
                {"topic": "丙", "feed": "HN", "rank": 3},
                {"topic": "丁", "cat": "沒列的", "feed": "PTT", "rank": 4, "also": [{"topic": "丁2", "feed": "HN"}]},
            ],
            "topics": {
                "Rust": [{"topic": "甲", "feed": "HN", "rank": 1}, {"topic": "戊", "feed": "HN", "rank": 2, "first": "2026-12-17T00:00:00Z"}],
                "拿掉的": [{"topic": "己"}],
            },
        }))
        .unwrap()
    }

    #[test]
    fn 收藏送成了_離線那份也是新的() {
        let it = |key: &str, at: i64, deleted: bool| -> SyncItem {
            serde_json::from_value(
                json!({"kind": "fav_video", "key": key, "at": at, "deleted": deleted}),
            )
            .unwrap()
        };
        let mut s = Saved::default();
        // 還沒拿過清單：不生出只有一筆的假清單
        s.sent(&[it("a", 1, false)]);
        assert!(s.raw("favs").is_null());
        s.set("favs", json!([it("a", 1, false)]), 0);
        s.sent(&[it("a", 2, true), it("b", 3, false)]);
        let favs: Vec<SyncItem> = s.get("favs").unwrap();
        assert_eq!(trend::keys_of(&favs, "fav_video"), ["b"]);
    }

    fn show(list: &TrendList, p: &str, site: &str) -> Vec<(String, Vec<String>)> {
        let now = trend::iso_ms("2026-12-17T01:00:00Z").unwrap();
        pick(list, &["Rust".into()], p, site, Sort::Hot, now)
            .into_iter()
            .map(|(t, rows)| (t, rows.iter().map(|r| r.topic.clone()).collect()))
            .collect()
    }

    fn s(title: &str, rows: &[&str]) -> (String, Vec<String>) {
        (title.into(), rows.iter().map(|x| x.to_string()).collect())
    }

    #[test]
    fn 全部含我的主題_去重_分段_其他在最後() {
        let l = list();
        let (rust, ai) = (s("Rust", &["戊"]), s("AI", &["乙", "甲"]));
        assert_eq!(show(&l, "all", ""), [rust, ai, s("其他", &["丙", "丁"])]);
        // 升溫、新進榜也含主題的卡
        assert_eq!(show(&l, "rising", ""), [s("AI", &["甲"])]);
        assert_eq!(show(&l, "new", ""), [s("Rust", &["戊"])]);
    }

    #[test]
    fn 站和分類一起選() {
        let l = list();
        assert_eq!(show(&l, "cat:AI", "HN"), [s("", &["甲"])]);
        assert_eq!(show(&l, "cat:其他", "HN"), [s("", &["丙", "丁"])]);
        assert_eq!(show(&l, "topic:Rust", ""), [s("", &["甲", "戊"])]);
        assert!(show(&l, "topic:Rust", "Dcard").is_empty());
    }

    #[test]
    fn 卡片的字() {
        let r = |v| serde_json::from_value::<TrendRow>(v).unwrap();
        let x = r(json!({"topic": "T", "feed": "HN", "line": "HN 1k 分"}));
        assert_eq!(site_line(&x), "HN 1k 分");
        let x = r(json!({"topic": "T", "feed": "PTT", "line": "20 推"}));
        assert_eq!(site_line(&x), "PTT 20 推");
        assert_eq!(site_line(&r(json!({"topic": "T"}))), "跨站");
        let x = r(json!({"topic": "GPT-6 發表！", "why": "", "why_spiking": "gpt6 發表"}));
        assert_eq!(why_line(&x), None, "只是標題再講一次");
        let x = r(json!({"topic": "GPT-6", "why": "今天開放下載"}));
        assert_eq!(why_line(&x), Some("今天開放下載"));
        // 只寫在哪發的：併進來源那行，line 有的不重複；一句話的照舊自己一行
        for (feed, line, why, site, own) in [
            (
                "Dcard",
                "Dcard 2.5k 心情 · 女孩",
                "女孩",
                "Dcard 2.5k 心情 · 女孩",
                None,
            ),
            (
                "PTT",
                "PTT 爆 · NBA",
                "NBA · jason",
                "PTT 爆 · NBA · jason",
                None,
            ),
            (
                "Threads",
                "Threads 3 讚",
                "@a.b",
                "Threads 3 讚 · @a.b",
                None,
            ),
            (
                "Reddit",
                "Reddit 1 分",
                "r/lego · i.redd.it",
                "Reddit 1 分 · r/lego",
                None,
            ),
            (
                "Digg",
                "Digg 3 分",
                "Denver lists both",
                "Digg 3 分",
                Some("Denver lists both"),
            ),
            (
                "HN",
                "HN 3 分",
                "今天開放下載",
                "HN 3 分",
                Some("今天開放下載"),
            ),
        ] {
            let x = r(json!({"topic": "T", "feed": feed, "line": line, "why": why}));
            assert_eq!((site_line(&x).as_str(), why_line(&x)), (site, own));
        }
        assert!(empty_why(&json!({"outcome": "nothing-solid", "weak_signal": "X"})).contains("X"));
    }

    #[test]
    fn 離線存檔_存讀刪() {
        let dir = std::env::temp_dir().join(format!("nook-hot-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(Saved::FILE);
        assert_eq!(Saved::load(&p), Saved::default());
        let mut x = Saved::default();
        x.set("list", json!({"rows": [{"topic": "甲"}]}), 5);
        x.set("trends", json!({"outcome": "ok", "items": [1, 2]}), 9);
        x.save(&p).unwrap();
        let y = Saved::load(&p);
        assert_eq!((y.at, &y), (5, &x));
        assert_eq!(y.get::<TrendList>("list").unwrap().rows[0].topic, "甲");
        assert_eq!(y.raw("trends"), &json!({"outcome": "ok"}));
        assert!(y.get::<TrendList>("沒有").is_none());
        // 私人的（重點、看過哪些、別的設定）不寫進檔案，記憶體裡的照舊
        let it = |kind: &str, key: &str| json!({"kind": kind, "key": key, "data": {}, "at": 1});
        let all = [
            it("note", "v"),
            it("history", "h"),
            it("settings", "x"),
            it("settings", "panel"),
            it("fav_video", "v"),
        ];
        x.set("favs", json!(all), 9);
        x.save(&p).unwrap();
        assert_eq!(x.raw("favs").as_array().unwrap().len(), 5);
        assert_eq!(Saved::load(&p).raw("favs"), &json!(all[3..]));
        Saved::forget(&p).unwrap();
        Saved::forget(&p).unwrap();
        assert!(!p.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
