//! 搜尋／跳到（Android 版的 ⌘K，同桌面 palette）：書架和 Wiki 頁在 Rust 這邊有，各頁和影音由 Kotlin 帶進來；
//! 比對、排序照 nook_core::find（跟桌面同一套），Kotlin 只畫列、點了開。

use jni::objects::{JClass, JString};
use jni::sys::jstring;
use jni::JNIEnv;
use nook_core::api::Book;
use nook_core::{find, shelf};
use serde_json::{json, Value};

use crate::{book_json, call, lock, string, text, wiki, SHELF};

/// 打字時最多列幾項（同桌面）
const LIMIT: usize = 30;

/// Kotlin 帶來的一項：kind 是 page（各頁和指令）或 media（影音，key 是那集的 id）
struct Extra {
    kind: String,
    title: String,
    note: String,
    key: Value,
}

/// `[{kind,title,note?,key?}]`；格式不對的項略過
fn extras(json: &str) -> Vec<Extra> {
    let v: Value = serde_json::from_str(json).unwrap_or_default();
    let s = |x: &Value, k: &str| x[k].as_str().unwrap_or_default().to_owned();
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|x| x["title"].is_string())
        .map(|x| Extra {
            kind: s(x, "kind"),
            title: s(x, "title"),
            note: s(x, "note"),
            key: x["key"].clone(),
        })
        .collect()
}

struct Row {
    v: Value,
    /// 比對用的字：標題加作者、來源、slug（同桌面 Pick 的 title＋extra）
    text: String,
}

fn row(kind: &str, title: &str, note: &str, key: Value, more: &str) -> Row {
    Row {
        v: json!({ "kind": kind, "title": title, "note": note, "key": key }),
        text: format!("{title} {more}"),
    }
}

fn book_row(b: &Book, note: Option<&str>) -> Row {
    let author = b.author.clone().unwrap_or_default();
    let mut r = row(
        "book",
        b.title(),
        note.unwrap_or(&author),
        json!(b.id),
        &author,
    );
    r.v["book"] = book_json(b);
    r
}

/// `{"rows":[{"kind":page|media|book|wiki|search,"title","note","key","book"?}]}`：
/// 沒打字是繼續讀的書（最多 3 本）和各頁；打字就比對全部、最多 30 項，最後一列「在 Wiki 全文搜」（key 是打的字）
fn rows(query: &str, extra: Vec<Extra>, books: &[Book], pages: &[(String, String)]) -> Value {
    let mine = |e: &Extra| row(&e.kind, &e.title, &e.note, e.key.clone(), &e.note);
    let out: Vec<Value> = if query.trim().is_empty() {
        shelf::continue_reading(books, 3)
            .into_iter()
            .map(|b| book_row(b, Some("繼續讀")))
            .chain(extra.iter().filter(|e| e.kind == "page").map(mine))
            .map(|r| r.v)
            .collect()
    } else {
        let mut all: Vec<Row> = extra
            .iter()
            .filter(|e| e.kind == "page")
            .map(mine)
            .collect();
        all.extend(books.iter().map(|b| book_row(b, None)));
        all.extend(pages.iter().map(|(slug, title)| {
            let name = if title.is_empty() {
                slug.rsplit('/').next().unwrap_or(slug)
            } else {
                title.as_str()
            };
            row("wiki", name, "Wiki", json!(slug), slug)
        }));
        all.extend(extra.iter().filter(|e| e.kind == "media").map(mine));
        let q = query.trim();
        let mut v: Vec<Value> = find::rank(q, all, |r| r.text.clone(), LIMIT)
            .into_iter()
            .map(|r| r.v)
            .collect();
        v.push(
            row(
                "search",
                &format!("在 Wiki 全文搜「{q}」"),
                "",
                json!(q),
                "",
            )
            .v,
        );
        v
    };
    json!({ "rows": out })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_find<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    query: JString<'l>,
    extra: JString<'l>,
) -> jstring {
    call(env, |env| {
        let (q, x) = (string(env, &query)?, string(env, &extra)?);
        let books = lock(&SHELF).clone();
        Ok(text(rows(&q, extras(&x), &books, &wiki::titles())))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(id: i64, name: &str, author: &str) -> Book {
        serde_json::from_value(json!({ "id": id, "filename": format!("{id}.pdf"), "display_name": name, "author": author })).unwrap()
    }

    fn extra() -> Vec<Extra> {
        extras(
            &json!([
                { "kind": "page", "title": "館藏", "key": 0 },
                { "kind": "page", "title": "Wiki", "key": 2 },
                { "kind": "media", "title": "深度學習導論 第 3 集", "note": "李宏毅", "key": "yt-dl3" },
                { "kind": "media", "note": "沒標題的略過" },
            ])
            .to_string(),
        )
    }

    fn p(k: &str, t: &str) -> (String, String) {
        (k.into(), t.into())
    }

    fn kinds(v: &Value) -> Vec<(String, String)> {
        v["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r["kind"].as_str().unwrap().into(),
                    r["title"].as_str().unwrap().into(),
                )
            })
            .collect()
    }

    #[test]
    fn 沒打字只列各頁_不列影音和wiki() {
        let pages = vec![("財經/均線".to_string(), "均線".to_string())];
        let got = kinds(&rows(" ", extra(), &[book(1, "Rust", "Klabnik")], &pages));
        assert_eq!(got, [p("page", "館藏"), p("page", "Wiki")]);
    }

    #[test]
    fn 打字比對書_wiki_影音_作者和來源也算_最後一列全文搜() {
        let pages = vec![
            ("ml/深度學習".to_string(), String::new()),
            ("財經/均線".to_string(), "均線".to_string()),
        ];
        let books = [
            book(1, "深度學習入門", "齋藤康毅"),
            book(2, "Rust", "Klabnik"),
        ];
        let v = rows("深度", extra(), &books, &pages);
        let got = kinds(&v);
        assert!(got.contains(&p("book", "深度學習入門")));
        // 沒標題的 wiki 頁用 slug 最後一段
        assert!(got.contains(&p("wiki", "深度學習")));
        assert!(got.contains(&p("media", "深度學習導論 第 3 集")));
        assert!(!got.iter().any(|(_, t)| t == "均線" || t == "Rust"));
        assert_eq!(got.last().unwrap(), &p("search", "在 Wiki 全文搜「深度」"));
        assert_eq!(v["rows"][got.len() - 1]["key"], "深度");
        // 作者、影音來源也比對；書那列帶整本書的欄位給 Kotlin 開
        let v = rows("klab", extra(), &books, &pages);
        assert_eq!(v["rows"][0]["book"]["id"], 2);
        assert_eq!(
            kinds(&rows("李宏毅", extra(), &books, &pages))[0].0,
            "media"
        );
        // media 的 key 原樣帶回（那集的 id）
        assert_eq!(
            rows("李宏毅", extra(), &books, &pages)["rows"][0]["key"],
            "yt-dl3"
        );
    }
}
