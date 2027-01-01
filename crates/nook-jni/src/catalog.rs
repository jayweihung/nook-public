//! 圖書館分頁（Android）：策展收進來的書。搜尋、篩選和排序在後端，接頁、分組在 nook_core::shelf（跟桌面同一份）；Kotlin 只畫。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};

use jni::objects::{JClass, JString};
use jni::sys::{jlong, jstring};
use jni::JNIEnv;
use nook_core::api::{ApiError, Domains, LibraryBook};
use nook_core::media::WIKI_POLL_MS;
use nook_core::shelf::{self, Filter, LibraryList};
use serde_json::{json, Value};

use crate::{
    api, api_err, book_filter, call, domains_json, fail, keyed, lock, string, text, LATE,
    SHELF_ROUND,
};

/// 上次拿到的：照 query、filter、sort 拿的書（可能好幾頁）、篩選列的分類。登出、換金鑰由 [`crate::forget_shelf`] 清
#[derive(Default)]
struct Lib {
    list: LibraryList,
    query: String,
    filter: Filter,
    sort: String,
    domains: Option<Domains>,
}

static LIB: LazyLock<Mutex<Lib>> = LazyLock::new(Mutex::default);
/// 換一次條件加一：卡住的那次（第一頁、下一頁、重拿）晚回來，不蓋掉後來的
static ASK: AtomicU64 = AtomicU64::new(0);
/// 拿下一頁一次加一：同一頁不接兩次
static MORE: AtomicU64 = AtomicU64::new(0);

pub fn forget() {
    *lock(&LIB) = Lib::default();
}

/// 連網照搜尋、篩選、排序拿第一頁，回 [`view`]；分類另外拿（[`domains`]），慢了書先出來
pub fn load(f: Filter, sort: &str, query: &str) -> Value {
    let ask = ASK.fetch_add(1, Ordering::SeqCst) + 1;
    let round = SHELF_ROUND.load(Ordering::SeqCst);
    let api = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    let mut list = LibraryList::default();
    match api.library_books(&f, sort, query, list.next()) {
        Ok(p) => list.add(p),
        Err(e) => return api_err(e),
    }
    {
        let mut g = lock(&LIB);
        if SHELF_ROUND.load(Ordering::SeqCst) != round {
            return fail("拿圖書館的途中換了帳號，請重新整理");
        }
        if ASK.load(Ordering::SeqCst) != ask {
            return fail(LATE);
        }
        let domains = g.domains.take();
        *g = Lib {
            list,
            query: query.to_owned(),
            filter: f,
            sort: sort.to_owned(),
            domains,
        };
    }
    view()
}

/// 分類（連網），回 [`view`]：篩選列和分組的名字才有。拿不到留著上次的
pub fn domains() -> Value {
    let round = SHELF_ROUND.load(Ordering::SeqCst);
    let got = match api().and_then(|a| a.library_domains()) {
        Ok(d) => d,
        Err(e) => return api_err(e),
    };
    {
        let mut g = lock(&LIB);
        if SHELF_ROUND.load(Ordering::SeqCst) != round {
            return fail("拿圖書館的途中換了帳號，請重新整理");
        }
        g.domains = Some(got);
    }
    view()
}

/// 連網拿下一頁接在後面（搜尋、篩選、排序照上次 [`load`]），回 [`view`]；途中換了條件就丟掉
pub fn more() -> Value {
    let ask = ASK.load(Ordering::SeqCst);
    let nth = MORE.fetch_add(1, Ordering::SeqCst) + 1;
    let round = SHELF_ROUND.load(Ordering::SeqCst);
    let (f, sort, query, page) = {
        let g = lock(&LIB);
        (
            g.filter.clone(),
            g.sort.clone(),
            g.query.clone(),
            g.list.next(),
        )
    };
    let got = match api().and_then(|a| a.library_books(&f, &sort, &query, page)) {
        Ok(p) => p,
        Err(e) => return api_err(e),
    };
    {
        let mut g = lock(&LIB);
        if SHELF_ROUND.load(Ordering::SeqCst) != round {
            return fail("拿圖書館的途中換了帳號，請重新整理");
        }
        if ASK.load(Ordering::SeqCst) != ask || MORE.load(Ordering::SeqCst) != nth {
            return fail(LATE);
        }
        g.list.add(got);
    }
    view()
}

/// 拿到的書照分類分組（不連網），left 是還有幾本沒拿，name 空的是沒分組：
/// `{"groups":[{"name","books":[{同書架的書,sub,score,shelf,cover}]}],"left","poll","domains":同 books(),"sorts":[{key,label}]}`。
/// kind 是 null 就開不了（沒有書檔或格式不認得），save 是 null 就沒有書檔、不能下載也不能整理；poll 大於 0：隔這麼多毫秒叫 [`poll`]
fn view() -> Value {
    let g = lock(&LIB);
    let domains = g.domains.as_ref();
    let groups = shelf::library_groups(
        &g.list.books,
        domains.map_or(&[], |d| &d.domains),
        &g.filter,
    );
    json!({
        "groups": groups.into_iter().map(|(name, books)| json!({
            "name": if name.is_empty() { name } else { format!("{name}（{}）", books.len()) },
            "books": books.into_iter().map(|b| row(b, domains)).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "left": g.list.left(),
        "poll": if g.list.busy_pages().is_empty() { 0 } else { WIKI_POLL_MS },
        "domains": domains.map(domains_json),
        "sorts": keyed(&shelf::library_sorts(domains)),
    })
}

/// Wiki 徽章、整理、下載那幾欄跟書架同一份（[`crate::book_json`]），再加圖書館自己的
fn row(b: &LibraryBook, d: Option<&Domains>) -> Value {
    let mut v = crate::book_json(&b.as_book());
    if !b.has_file() {
        v["kind"] = Value::Null;
        v["save"] = Value::Null;
        v["ingest"] = json!(false); // 後端沒有書檔不收
    }
    v["sub"] = json!(shelf::library_sub(b, d));
    v["score"] = json!(b.relevance_score.map(|s| format!("{}分", s.round())));
    v["shelf"] = json!(b.in_shelf == Some(true));
    v["cover"] = json!(b.thumbnail_path.as_deref().is_some_and(|t| !t.is_empty()));
    v
}

/// 剛排進 Wiki 的那本（書架或圖書館按的）：手上的圖書館也有就換徽章
pub fn queued(id: i64, status: &str) {
    lock(&LIB).list.queued(id, status);
}

/// 有書在排隊、整理中：只重拿有那些書的那幾頁，換 Wiki 狀態，回 [`view`]；拿不到的那頁留著舊的
pub fn poll() -> Value {
    let ask = ASK.load(Ordering::SeqCst);
    let round = SHELF_ROUND.load(Ordering::SeqCst);
    let (f, sort, query, pages) = {
        let g = lock(&LIB);
        (
            g.filter.clone(),
            g.sort.clone(),
            g.query.clone(),
            g.list.busy_pages(),
        )
    };
    for page in pages {
        match api().and_then(|a| a.library_books(&f, &sort, &query, page)) {
            Ok(p) => {
                let mut g = lock(&LIB);
                if SHELF_ROUND.load(Ordering::SeqCst) != round {
                    return fail("拿圖書館的途中換了帳號，請重新整理");
                }
                if ASK.load(Ordering::SeqCst) != ask {
                    return fail(LATE);
                }
                g.list.refresh(p);
            }
            Err(e @ ApiError::Unauthorized) => return api_err(e),
            Err(_) => break,
        }
    }
    view()
}

/// 加入書架：成功回 `{}`（那本記成在書架上）。寫入這支 401／403 是舊連結沒有權限，不登出（同桌面）
pub fn add(id: i64) -> Value {
    match api().and_then(|a| a.add_to_shelf(id)) {
        Ok(()) => {
            for b in lock(&LIB).list.books.iter_mut().filter(|b| b.id == id) {
                b.in_shelf = Some(true);
            }
            json!({})
        }
        Err(ApiError::Unauthorized | ApiError::Http(403)) => fail(shelf::NO_WRITE),
        Err(e) => fail(format!("加入書架失敗：{e}")),
    }
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_library<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    query: JString<'l>,
    domain: jlong,
    sub: jlong,
    level: JString<'l>,
    nature: JString<'l>,
    sort: JString<'l>,
) -> jstring {
    call(env, |env| {
        let f = book_filter(env, domain, sub, &level, &nature)?;
        let (q, s) = (string(env, &query)?, string(env, &sort)?);
        Ok(text(load(f, &s, &q)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_libraryDomains<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(domains())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_libraryMore<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(more())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_libraryPoll<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(poll())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_libraryAdd<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    id: jlong,
) -> jstring {
    call(env, |_| Ok(text(add(id))))
}

/// 從讀取到按下之間換了帳號，就不能用新帳號發出上一個畫面的請求。
fn curation(start: bool, expected: jlong) -> Value {
    let round = SHELF_ROUND.load(Ordering::SeqCst);
    if start && expected != round as jlong {
        return json!({});
    }
    let Ok(client) = api() else { return json!({}) };
    if SHELF_ROUND.load(Ordering::SeqCst) != round {
        return json!({});
    }
    let Some(p) = client.curation(start) else {
        return json!({});
    };
    if SHELF_ROUND.load(Ordering::SeqCst) != round {
        return json!({});
    }
    let mut view = json!(p);
    view["round"] = json!(round);
    view["note"] = json!(nook_core::curation::NOTE);
    view
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_libraryCuration<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    start: jni::sys::jboolean,
    round: jlong,
) -> jstring {
    call(env, |_| Ok(text(curation(start != 0, round))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{set_token, test_global};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn 立即找書_換帳號後不能送舊畫面的請求() {
        let _g = test_global();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let site = format!("http://{}", listener.local_addr().unwrap());
        set_token(&site, Some("first".into())).unwrap();
        let old = SHELF_ROUND.load(Ordering::SeqCst);
        set_token(&site, Some("next".into())).unwrap();
        // 讓誤送立即斷線，避免回歸時卡在讀取。
        drop(listener);
        assert_eq!(curation(true, old as jlong), json!({}));
        set_token(&site, None).unwrap();
    }

    #[test]
    fn 圖書館_拿書_再載入_加入書架_登出就清() {
        let _g = test_global();
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let site = format!("http://{}", l.local_addr().unwrap());
        // 依序：書單、分類、下一頁、加入成功、加入被擋（401）、整理到 Wiki、等整理好重拿那頁
        let books = r#"{"items":[
            {"id":1,"display_name":"期權","file_type":"pdf","file_path":"/x","relevance_score":87.6,"level":"advanced",
             "domains":[{"id":11,"name":"技術分析","parent_id":1}],"in_shelf":false},
            {"id":2,"display_name":"線代","file_type":"pdf","file_path":"","domains":[],"in_shelf":true}],"total":51}"#;
        let page2 = r#"{"items":[{"id":3,"display_name":"期權二","domains":[]}],"total":51}"#;
        let doms = r#"{"domains":[{"id":1,"name":"財經","book_count":1,"parent_id":null},
            {"id":11,"name":"技術分析","book_count":1,"parent_id":1}],"total_count":2}"#;
        let done = r#"{"items":[{"id":1,"display_name":"期權","wiki_status":"done","wiki_slug":"書摘/期權.md","domains":[]}],"total":51}"#;
        let h = std::thread::spawn(move || {
            [("200 OK", books), ("200 OK", doms), ("200 OK", page2), ("200 OK", "{}"), ("401 Unauthorized", "{}"),
             ("200 OK", r#"{"ok":true,"id":9,"status":"pending"}"#), ("200 OK", done)].map(
                |(status, body)| {
                    let (mut s, _) = l.accept().unwrap();
                    let (mut req, mut buf) = (String::new(), [0; 4096]);
                    // POST 的內容也要讀完才關：還有沒讀的就關，對方會收到連線重設
                    let whole = |r: &str| {
                        r.split_once("\r\n\r\n").is_some_and(|(h, b)| {
                            let h = h.to_ascii_lowercase();
                            match h.split("content-length: ").nth(1) {
                                Some(n) => b.len() >= n.lines().next().unwrap().trim().parse().unwrap(),
                                None => !h.contains("chunked") || b.ends_with("0\r\n\r\n"),
                            }
                        })
                    };
                    while !whole(&req) {
                        let n = s.read(&mut buf).unwrap();
                        req.push_str(&String::from_utf8_lossy(&buf[..n]));
                    }
                    let len = body.len();
                    write!(s, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n{body}").unwrap();
                    req.lines().next().unwrap().to_owned()
                },
            )
        });
        set_token(&site, Some("k".into())).unwrap();
        let f = Filter {
            domain: Some(1),
            ..Default::default()
        };
        // 書先出來，分類到了才有篩選列和分組的名字
        let v = load(f, shelf::LIBRARY_SORTS[0].0, "期權");
        assert_eq!((&v["left"], &v["domains"]), (&json!(1), &Value::Null));
        let v = domains();
        assert_eq!(v["left"], 1);
        assert_eq!(v["groups"][0]["name"], "財經 > 技術分析（1）");
        let a = &v["groups"][0]["books"][0];
        assert_eq!(
            (&a["kind"], &a["score"], &a["shelf"]),
            (&json!("pdf"), &json!("88分"), &json!(false))
        );
        assert_eq!(
            (&a["sub"], &a["save"]),
            (&json!("進階 · 技術分析"), &json!("期權.pdf"))
        );
        // 沒有書檔：開不了
        let b = &v["groups"][1]["books"][0];
        assert_eq!((&b["kind"], &b["shelf"]), (&Value::Null, &json!(true)));
        assert_eq!(v["domains"]["top"][0]["subs"][0]["name"], "技術分析");
        // 假後端的 domains 沒給選單：排序、難度用寫死的
        assert_eq!(v["sorts"][0]["key"], "discovered_at");
        let v = more();
        assert_eq!(
            (&v["left"], v["groups"].as_array().unwrap().len()),
            (&json!(0), 2)
        );

        assert_eq!(add(1), json!({}));
        assert_eq!(view()["groups"][0]["books"][0]["shelf"], true);
        assert_eq!(add(2), json!({ "error": shelf::NO_WRITE })); // 沒有 login：不登出

        // 沒有書檔的不能整理；排進去徽章先換，重拿後點得開 Wiki 頁
        let b = view()["groups"][1]["books"][0].clone();
        assert_eq!((&b["ingest"], &b["save"]), (&json!(false), &Value::Null));
        let of1 = |v: &Value| v["groups"][0]["books"][0].clone();
        assert_eq!(of1(&view())["ingest"], true);
        assert_eq!(view()["poll"], 0);
        assert_eq!(crate::book_ingest(1), json!({ "status": "pending" }));
        let v = view();
        assert_eq!(
            (&of1(&v)["wiki"], &of1(&v)["ingest"]),
            (&json!("W 排隊"), &json!(false))
        );
        assert_eq!(v["poll"], WIKI_POLL_MS);
        let v = poll();
        assert_eq!(
            (&of1(&v)["wiki"], &of1(&v)["page"]),
            (&json!("W ✓"), &json!("書摘/期權"))
        );
        assert_eq!((&v["poll"], &of1(&v)["shelf"]), (&json!(0), &json!(true)));
        let reqs = h.join().unwrap();
        // 下一頁照同樣的搜尋、篩選、排序
        assert_eq!(reqs[0].replace("page=1 ", "page=2 "), reqs[2]);
        assert!(
            reqs[0].contains("domain_id=1") && reqs[0].contains("&q=%"),
            "{}",
            reqs[0]
        );
        assert_eq!(reqs[6], reqs[0]);
        assert!(reqs[3].starts_with("POST /") && reqs[3].contains("/library/books/1/add-to-shelf"));

        set_token("http://127.0.0.1:9", None).unwrap();
        assert_eq!(view()["groups"], json!([]));
        assert_eq!(view()["domains"], Value::Null);
    }
}
