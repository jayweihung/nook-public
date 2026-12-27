//! 整理進 Wiki 的排隊名單：正在整理、排隊、最近完成（同網頁書架頁的 WikiIngestPanel），還沒開始的可以取消。
//! 排好的列、說明的句子都在這裡，電腦版和手機照著畫。

use serde::{Deserialize, Serialize};

use crate::api::{lenient_vec, ApiError, Client, Result};
use crate::media::{self, NO_RIGHT};
use crate::trend::iso_ms;

/// 名單開著時多久重拿一次：有在跑的、都沒有在跑的（同網頁）
pub const BUSY_MS: u64 = 15_000;
pub const IDLE_MS: u64 = 60_000;

/// 最近完成只列這麼多（同網頁）
const FINISHED: usize = 15;

#[derive(Debug, Clone, Default, Deserialize)]
struct Item {
    id: i64,
    status: String,
    #[serde(default)]
    name: Option<String>,
    /// 排隊、整理中的：負責的那位停著，停到幾點；整理好的：還在等建站
    #[serde(default)]
    wait: Option<String>,
    #[serde(default)]
    progress: Option<serde_json::Value>,
    /// 只補圖，不是再整理一次
    #[serde(default)]
    figures_only: bool,
    #[serde(default)]
    result_slug: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    requested_at: Option<String>,
    #[serde(default)]
    done_at: Option<String>,
}

/// 名單上的一列
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Row {
    pub id: i64,
    pub name: String,
    /// 下面的小字：做到哪、幾點排的、花多久、為什麼失敗
    pub sub: String,
    /// 整理中做到幾成（0–100）；不知道是 None
    pub pct: Option<u8>,
    /// 失敗的（小字要用警告色）
    pub bad: bool,
    /// 整理好、打得開的 Wiki 頁
    pub page: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Queue {
    /// 最上面那一句：現在在整理哪一件、停到幾點
    pub line: String,
    pub running: Vec<Row>,
    /// 照會做的順序；都可以取消
    pub waiting: Vec<Row>,
    pub finished: Vec<Row>,
}

impl Queue {
    pub fn busy(&self) -> bool {
        !(self.running.is_empty() && self.waiting.is_empty())
    }

    pub fn poll_ms(&self) -> u64 {
        if self.busy() {
            BUSY_MS
        } else {
            IDLE_MS
        }
    }
}

/// `2026-12-22 13:05:00` → `12/22 13:05`
fn short(at: Option<&str>) -> Option<String> {
    let s = at?;
    iso_ms(s)?;
    Some(format!(
        "{}/{} {}",
        s.get(5..7)?,
        s.get(8..10)?,
        s.get(11..16)?
    ))
}

/// 排入到結束花了多久；兩個都是台灣時間，直接相減
fn took(i: &Item) -> Option<String> {
    let ms = iso_ms(i.done_at.as_deref()?)? - iso_ms(i.requested_at.as_deref()?)?;
    let m = (ms >= 0).then_some((ms + 30_000) / 60_000)?;
    Some(match (m / 60, m % 60) {
        (0, m) => format!("{m} 分"),
        // 排很久才輪到的：「1547 小時」看不出多久
        (h, _) if h >= 48 => format!("{} 天", (h + 12) / 24),
        (h, m) => format!("{h} 小時 {m} 分"),
    })
}

/// 有字才算
fn some(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

impl Item {
    fn name(&self) -> String {
        let n = some(&self.name).unwrap_or("（沒有名稱）");
        if self.figures_only {
            format!("{n}（補圖）")
        } else {
            n.to_owned()
        }
    }

    fn num(&self, k: &str) -> Option<f64> {
        self.progress.as_ref()?.get(k)?.as_f64()
    }

    fn label(&self) -> Option<&str> {
        let l = self.progress.as_ref()?.get("label")?.as_str()?.trim();
        (!l.is_empty()).then_some(l)
    }

    fn pct(&self) -> Option<u8> {
        let (d, t) = (self.num("done")?, self.num("total")?);
        (t > 0.).then(|| (d / t * 100.).clamp(0., 100.).round() as u8)
    }

    fn row(&self) -> Row {
        let (done, bad) = (self.status == "done", self.status == "failed");
        let mut sub: Vec<String> = Vec::new();
        match self.status.as_str() {
            "processing" => {
                sub.push(self.label().unwrap_or("整理中").to_owned());
                sub.extend(self.pct().map(|p| format!("{p}%")));
                sub.extend(some(&self.wait).map(str::to_owned));
            }
            "done" | "failed" => {
                if bad {
                    sub.push(some(&self.error).unwrap_or("整理失敗").to_owned());
                }
                sub.extend(took(self).map(|t| format!("花 {t}")));
                sub.extend(short(self.done_at.as_deref()));
                sub.extend(some(&self.wait).filter(|_| done).map(str::to_owned));
            }
            s => {
                if s == "unassigned" {
                    sub.push("沒有對應的學院，等指定".into());
                }
                sub.extend(self.label().map(str::to_owned));
                sub.extend(short(self.requested_at.as_deref()).map(|t| format!("{t} 排入")));
            }
        }
        let open = done && !self.figures_only && some(&self.wait).is_none();
        Row {
            id: self.id,
            name: self.name(),
            sub: sub.join(" · "),
            pct: self.pct().filter(|_| self.status == "processing"),
            bad,
            page: (media::wiki_page(Some("done"), self.result_slug.as_deref()))
                .filter(|_| open)
                .map(str::to_owned),
        }
    }
}

/// 後端給的（新的在前）→ 名單
fn arrange(items: Vec<Item>, video: bool) -> Queue {
    let is = |s: &'static [&'static str]| {
        items
            .iter()
            .filter(move |i| s.contains(&i.status.as_str()))
            .collect::<Vec<_>>()
    };
    let running = is(&["processing"]);
    let mut waiting = is(&["pending", "unassigned"]);
    // 後端算好前面還有幾件的照它，沒有的排後面；一樣的先排先做
    waiting.sort_by_key(|i| (i.num("ahead").map_or(i64::MAX, |n| n as i64), i.id));
    let finished = is(&["done", "failed"]);

    let unit = if video { "集" } else { "本" };
    // 有好幾件時先講真的在動的那件
    let now = running.iter().find(|i| some(&i.wait).is_none());
    let line = if let Some(i) = now.or(running.first()) {
        let more = match waiting.len() {
            0 => String::new(),
            n => format!("，後面排隊 {n} {unit}"),
        };
        match some(&i.wait) {
            Some(w) => format!("《{}》整理到一半，{w}{more}", i.name()),
            None => {
                // 同時有好幾件在動（停著的不算）
                let n = running.iter().filter(|i| some(&i.wait).is_none()).count();
                let all = if n > 1 {
                    format!("等 {n} {unit}")
                } else {
                    String::new()
                };
                format!("正在整理《{}》{all}{more}", i.name())
            }
        }
    } else if !waiting.is_empty() {
        // 停著的那位：「暫停中，10/17（六）10:00 開始 · 原因：…」
        let why = match waiting.iter().find_map(|i| some(&i.wait)) {
            Some(w) => format!("{}編纂{w}", if video { "影音" } else { "" }),
            None => "輪到就會開始整理".into(),
        };
        format!("排隊 {} {unit}，{why}", waiting.len())
    } else if let Some(i) = finished.first() {
        let how = if i.status == "done" {
            "完成"
        } else {
            "失敗"
        };
        format!("現在沒有在整理的。上次{how}《{}》", i.name())
    } else {
        "還沒有整理過".into()
    };
    let rows = |l: Vec<&Item>| l.into_iter().map(Item::row).collect::<Vec<_>>();
    Queue {
        line,
        running: rows(running),
        waiting: rows(waiting),
        finished: rows(finished.into_iter().take(FINISHED).collect()),
    }
}

/// 取消沒成功的說明
pub fn cancel_error(e: &ApiError) -> String {
    match e {
        ApiError::Http(403) => NO_RIGHT.into(),
        ApiError::Http(404) => "沒取消：這一件是別人排的，或已經不在名單上".into(),
        ApiError::Http(409) => "沒取消：已經開始整理，或已經結束了".into(),
        e => format!("沒取消：{e}"),
    }
}

impl Client {
    /// 整理進 Wiki 的名單：video 是影音那份，不然是書那份
    pub fn wiki_queue(&self, video: bool) -> Result<Queue> {
        let kind = if video { "video" } else { "book" };
        let mut v: serde_json::Value = self.get_json(
            "/knowledge/wiki/queue/recent",
            &[("kind", kind.into()), ("limit", "100".into())],
        )?;
        // 不是物件、沒有 items 就是格式不對，不要說成「還沒有整理過」
        let items = (v.get_mut("items").map(|i| i.take()))
            .filter(|i| i.is_array())
            .ok_or_else(|| ApiError::Parse("排隊名單沒有 items".into()))?;
        Ok(arrange(lenient_vec(items), video))
    }

    /// 取消還沒開始的那一件（跟選集員建議的「不要」同一支）
    pub fn wiki_cancel(&self, id: i64) -> Result<()> {
        self.answer_suggestion(id, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn made(v: serde_json::Value, video: bool) -> Queue {
        arrange(lenient_vec(v), video)
    }

    #[test]
    fn 分成在做_排隊_結束_照會做的順序() {
        let q = made(
            json!([
                {"id": 9, "name": "剛排的急件", "status": "pending", "wait": null, "requested_at": "2026-12-22 14:00:00",
                 "progress": {"ahead": 1, "label": "前面還有 1 件"}},
                {"id": 8, "name": "建議", "status": "proposed"},
                {"id": 7, "name": "沒人收", "status": "unassigned", "requested_at": "2026-12-22 13:00:00"},
                {"id": 6, "name": "取消掉的", "status": "cancelled"},
                {"id": 5, "name": "先排的", "status": "pending", "requested_at": "2026-12-21 09:30:00",
                 "progress": {"ahead": 2, "label": "前面還有 2 件"}},
                {"id": 4, "name": "On Food", "status": "processing",
                 "progress": {"done": 1, "total": 3, "label": "第 1/3 段"}},
                {"壞的": 1}
            ]),
            false,
        );
        let ids = |l: &[Row]| l.iter().map(|r| r.id).collect::<Vec<_>>();
        assert_eq!(ids(&q.running), [4]);
        assert_eq!(ids(&q.waiting), [9, 5, 7]);
        assert!(q.finished.is_empty() && q.busy());
        assert_eq!(q.poll_ms(), BUSY_MS);
        assert_eq!(q.line, "正在整理《On Food》，後面排隊 3 本");
        assert_eq!(q.running[0].sub, "第 1/3 段 · 33%");
        assert_eq!(q.running[0].pct, Some(33));
        assert_eq!(q.waiting[0].sub, "前面還有 1 件 · 12/22 14:00 排入");
        assert_eq!(
            q.waiting[2].sub,
            "沒有對應的學院，等指定 · 12/22 13:00 排入"
        );
    }

    #[test]
    fn 結束的_花多久_失敗原因_打不打得開() {
        let at = |s: &str, d: &str| (format!("2026-12-22 {s}"), format!("2026-12-22 {d}"));
        let (a, b) = at("10:00:00", "12:13:10");
        let q = made(
            json!([
                {"id": 4, "name": "A", "status": "done", "result_slug": "書/A/index.md", "requested_at": a, "done_at": b},
                {"id": 3, "name": "B", "status": "done", "result_slug": "書/B", "wait": "已整理好，等建站", "requested_at": a, "done_at": b},
                {"id": 2, "name": "C", "status": "done", "result_slug": "書/C", "figures_only": true, "done_at": b},
                {"id": 1, "name": "D", "status": "failed", "error": "抓不到檔案", "requested_at": b, "done_at": a}
            ]),
            false,
        );
        let f = &q.finished;
        assert_eq!(f[0].page.as_deref(), Some("書/A"));
        assert_eq!(f[0].sub, "花 2 小時 13 分 · 12/22 12:13");
        assert_eq!(f[1].page, None);
        assert_eq!(f[1].sub, "花 2 小時 13 分 · 12/22 12:13 · 已整理好，等建站");
        assert_eq!((f[2].name.as_str(), &f[2].page), ("C（補圖）", &None));
        // 時間倒過來就不寫花多久
        assert_eq!(
            (f[3].bad, f[3].sub.as_str()),
            (true, "抓不到檔案 · 12/22 10:00")
        );
        assert_eq!(q.line, "現在沒有在整理的。上次完成《A》");
        let q = made(
            json!([{"id": 1, "name": "A", "status": "done", "requested_at": "2026-10-16 11:00:00", "done_at": "2026-12-19 22:10:00"}]),
            true,
        );
        assert_eq!(q.finished[0].sub, "花 64 天 · 12/19 22:10");
        assert_eq!(q.poll_ms(), IDLE_MS);
    }

    #[test]
    fn 停著的時候說停到幾點() {
        let q = made(
            json!([{"id": 1, "name": "A", "status": "pending", "wait": "暫停中，12/23（三）14:00 開始 · 原因：用量"}]),
            true,
        );
        assert_eq!(
            q.line,
            "排隊 1 集，影音編纂暫停中，12/23（三）14:00 開始 · 原因：用量"
        );
        assert_eq!(q.waiting[0].sub, "");
        // 做到一半停下來的，不說成正在整理
        let q = made(
            json!([{"id": 1, "name": "A", "status": "processing", "wait": "停著，12/22 23:10 之後沒有動",
                    "progress": {"label": "已寫 2 頁"}}]),
            false,
        );
        assert_eq!(q.line, "《A》整理到一半，停著，12/22 23:10 之後沒有動");
        assert_eq!(q.running[0].sub, "已寫 2 頁 · 停著，12/22 23:10 之後沒有動");
        let q = made(
            json!([{"id": 1, "name": "A", "status": "processing", "wait": "停著，12/22 23:10 之後沒有動"},
                   {"id": 2, "name": "B", "status": "processing"}]),
            false,
        );
        assert_eq!(q.line, "正在整理《B》");
        let q = made(
            json!([{"id": 1, "name": "A", "status": "processing"},
                   {"id": 2, "name": "B", "status": "processing"},
                   {"id": 3, "name": "C", "status": "processing", "wait": "停著，12/22 23:10 之後沒有動"},
                   {"id": 4, "name": "D", "status": "pending"}]),
            false,
        );
        assert_eq!(q.line, "正在整理《A》等 2 本，後面排隊 1 本"); // 停著的 C 不算
        assert_eq!(made(json!([]), true).line, "還沒有整理過");
    }

    #[test]
    fn 取消沒成功的說明() {
        assert_eq!(cancel_error(&ApiError::Http(403)), NO_RIGHT);
        assert!(cancel_error(&ApiError::Http(404)).contains("別人排的"));
        assert!(cancel_error(&ApiError::Http(409)).contains("已經開始"));
    }
}
