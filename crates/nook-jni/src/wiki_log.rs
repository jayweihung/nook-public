//! Wiki 閱讀紀錄（同桌面 wiki/read.rs）：書架進度、難度地圖、閱讀歷史。算法在 nook_core::wiki_read，
//! 這裡把它組成 Kotlin 直接畫的樣子；資料留在 wiki.rs（下一頁提醒、先修用的是同一份）。

use jni::objects::{JClass, JString};
use jni::sys::jstring;
use jni::JNIEnv;
use nook_core::wiki::norm_slug;
use nook_core::wiki_read::{self as core, History, LevelNode, Mark, ShelfRow, Status};
use serde_json::{json, Value};

use crate::{call, string, text};

/// 閱讀歷史最多列幾筆（同桌面）
const LOG_MAX: usize = 40;

fn shelf_row(h: &History, r: &ShelfRow) -> Value {
    json!({
        "book": r.book,
        "title": r.title,
        "sub": format!("{}/{}", r.read, r.total),
        "pct": r.read * 100 / r.total.max(1),
        // 開始讀了就不用再標想讀
        "want": matches!(r.status, Status::Want | Status::New).then_some(r.status == Status::Want),
        "done": r.status == Status::Done,
        "go": r.go(),
        "next": r.next.as_ref().map(|p| json!({ "slug": p, "label": h.label(p) })),
    })
}

fn map_book(h: &History, n: &LevelNode) -> Value {
    let names = |v: &[String]| {
        if v.is_empty() {
            "沒有".to_string()
        } else {
            v.iter().map(|b| h.label(b)).collect::<Vec<_>>().join("、")
        }
    };
    json!({
        "book": n.book,
        "title": n.title,
        "started": n.started,
        "pre": n.pre,
        "post": n.post,
        "note": format!("先讀：{}\n之後：{}", names(&n.pre), names(&n.post)),
    })
}

/// `{"head","shelf":[{"label","rows"}],"map":[{"domain","levels":[{"label","books"}]}],"days":[{"day","time"|null,"part"}],"log":[{"slug","label","day","time"}]}`；
/// part 是 0–100，最久的那天是 100
pub fn view(h: &History, today: i64) -> Value {
    let rows = h.rows();
    let shelf = Status::ALL.into_iter().filter_map(|s| {
        let v: Vec<Value> = rows
            .iter()
            .filter(|r| r.status == s)
            .map(|r| shelf_row(h, r))
            .collect();
        (!v.is_empty()).then(|| json!({ "label": format!("{} {}", s.label(), v.len()), "rows": v }))
    });
    let nodes = h.level_map();
    let levels = core::map_levels(&nodes);
    let mut domains: Vec<&str> = Vec::new();
    for n in &nodes {
        if !domains.contains(&n.domain()) {
            domains.push(n.domain());
        }
    }
    let map = domains.iter().map(|d| {
        // 手機一個程度一段往下排，沒有書的程度不佔位置
        let v: Vec<Value> = levels
            .iter()
            .filter_map(|lv| {
                let b: Vec<Value> = nodes
                    .iter()
                    .filter(|n| n.domain() == *d && n.level == *lv)
                    .map(|n| map_book(h, n))
                    .collect();
                (!b.is_empty()).then(|| json!({ "label": lv, "books": b }))
            })
            .collect();
        json!({ "domain": d, "levels": v })
    });
    let week = h.week(today);
    let max = week.iter().copied().max().unwrap_or(0).max(1);
    let days = week.iter().enumerate().map(|(i, &s)| {
        json!({
            "day": core::weekday(today - 6 + i as i64),
            "time": (s > 0).then(|| core::duration(s)),
            "part": u64::from(s) * 100 / u64::from(max),
        })
    });
    let log = h.entries.iter().take(LOG_MAX).map(|e| {
        json!({
            "slug": norm_slug(&e.path),
            "label": h.label(&e.path),
            "day": e.day.get(5..).unwrap_or(&e.day).replace('-', "/"),
            "time": core::duration(e.seconds),
        })
    });
    json!({
        "head": format!("連續 {} 天 · 近 7 天 {}", h.streak(today), core::duration(week.iter().sum())),
        "shelf": shelf.collect::<Vec<_>>(),
        "map": map.collect::<Vec<_>>(),
        "days": days.collect::<Vec<_>>(),
        "log": log.collect::<Vec<_>>(),
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiLog<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(crate::wiki::log())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiMark<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    book: JString<'l>,
    mark: JString<'l>,
) -> jstring {
    call(env, |env| {
        let mark = match string(env, &mark)?.as_str() {
            "want" => Some(Mark::Want),
            "done" => Some(Mark::Done),
            _ => None,
        };
        Ok(text(crate::wiki::mark(&string(env, &book)?, mark)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 書架分組_地圖_歷史() {
        let h: History = serde_json::from_value(json!({
            "books": [
                { "book": "ai/a", "title": "甲書", "level": "入門", "pages": ["ai/a/1", "ai/a/2"],
                  "titles": { "ai/a/1": "第一章", "ai/a/2": "第二章" } },
                { "book": "ai/b", "title": "乙書", "level": "進階", "pages": ["ai/b/1"],
                  "prereqs": [{ "label": "甲", "page": "ai/a/1" }] },
            ],
            "shelf": { "ai/b": "want" },
            "read_paths": ["ai/a/1"],
            "entries": [
                { "path": "ai/a/1", "day": "2026-10-02", "seconds": 1080 },
                { "path": "ai/a/1", "day": "2026-10-01", "seconds": 540 },
            ],
        }))
        .unwrap();
        // 2026-10-02（星期五）台北中午
        let today = core::taipei_day(nook_core::trend::iso_ms("2026-10-02T04:00:00Z").unwrap());
        let v = view(&h, today);
        assert_eq!(v["head"], "連續 2 天 · 近 7 天 27 分");
        assert_eq!(v["shelf"][0]["label"], "在讀 1");
        let a = &v["shelf"][0]["rows"][0];
        assert_eq!((&a["sub"], &a["pct"]), (&json!("1/2"), &json!(50)));
        assert_eq!((&a["want"], &a["done"]), (&Value::Null, &json!(false)));
        assert_eq!(a["next"], json!({ "slug": "ai/a/2", "label": "第二章" }));
        assert_eq!(v["shelf"][1]["label"], "想讀 1");
        assert_eq!(v["shelf"][1]["rows"][0]["want"], true);
        assert_eq!(
            (&a["go"], &v["shelf"][1]["rows"][0]["go"]),
            (&json!("接著讀"), &json!("開始讀"))
        );
        // 地圖：沒有書的程度不列；先讀、之後寫書名
        let lv = &v["map"][0]["levels"];
        assert_eq!(lv.as_array().unwrap().len(), 2);
        assert_eq!(lv[0]["books"][0]["note"], "先讀：沒有\n之後：乙書");
        assert_eq!(lv[1]["books"][0]["pre"], json!(["ai/a"]));
        // 歷史：最後一格是今天
        assert_eq!(
            v["days"][6],
            json!({ "day": "五", "time": "18 分", "part": 100 })
        );
        assert_eq!(v["days"][5]["part"], 50);
        assert_eq!(v["days"][0]["time"], Value::Null);
        assert_eq!(v["log"][0]["label"], "第一章");
        assert_eq!(v["log"][0]["day"], "10/02");
    }
}
