use std::io::{BufRead, BufReader, Read, Write};
use std::thread::JoinHandle;

use super::*;
use crate::api::tests::{client, reply};
use crate::api::Token;
use crate::cache::BookCache;
use crate::words::{say, Lookup, NewLine};

type Step = (Vec<u8>, Box<dyn FnOnce() + Send>);

/// 一個連線一份：收完請求、先跑 `FnOnce`、再回。交回每個請求（方法、網址、內文，原樣）
fn serve(steps: Vec<Step>) -> (String, JoinHandle<Vec<String>>) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let h = std::thread::spawn(move || {
        let mut out = Vec::new();
        for (resp, before) in steps {
            let (mut s, _) = l.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let (mut first, mut len, mut chunked) = (String::new(), 0, false);
            loop {
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                let low = line.to_ascii_lowercase();
                if let Some(v) = low.strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
                chunked |= low.contains("chunked");
                if first.is_empty() {
                    first = line.replace(" HTTP/1.1", "").trim().to_owned();
                }
            }
            if chunked {
                let mut size = String::new();
                r.read_line(&mut size).unwrap();
                len = usize::from_str_radix(size.trim(), 16).unwrap();
            }
            let mut body = vec![0; len];
            r.read_exact(&mut body).unwrap();
            out.push(format!("{first} {}", String::from_utf8_lossy(&body)));
            before();
            let _ = s.write_all(&resp);
        }
        out
    });
    (base, h)
}

fn ok(body: &str) -> Step {
    code("200 OK", body)
}

fn code(status: &str, body: &str) -> Step {
    let head = "Content-Type: application/json\r\n";
    (reply(status, head, body.as_bytes()), Box::new(|| {}))
}

fn cache(tag: &str) -> BookCache {
    let d = std::env::temp_dir().join(format!("nook-words-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    BookCache::open(d).unwrap()
}

/// 關掉 App 再開
fn reopen(c: BookCache) -> BookCache {
    let d = c.dir().to_owned();
    drop(c);
    BookCache::open(d).unwrap()
}

/// 測試的假後端每次換埠，帳號是照「站台＋金鑰」認的：檔案裡的人換成這次的再開
fn moved(c: BookCache, api: &Client) -> BookCache {
    let p = c.dir().join(STATE);
    let mut s: State = read(&p).unwrap();
    s.who = who(api);
    fs::write(&p, serde_json::to_vec(&s).unwrap()).unwrap();
    reopen(c)
}

fn offline() -> Client {
    client("http://127.0.0.1:1")
}

fn draft(word: &str, start: i64) -> Draft {
    let look = Lookup {
        word: word.into(),
        ..Lookup::default()
    };
    let line = NewLine {
        kind: "media".into(),
        video_id: Some("v1".into()),
        start_ms: Some(start),
        end_ms: Some(start + 900),
        text: format!("a {word}."),
        zh: None,
        surface: word.into(),
        range: Some((2, 2 + word.len())),
    };
    Draft::new(look, &Default::default(), "", Some(line))
}

fn item(id: i64, word: &str, more: &str) -> String {
    format!(r#"{{"id":{id},"key":"word:{id}","word":"{word}","state":"new"{more}}}"#)
}

fn saved(result: &str, item: &str) -> Step {
    ok(&format!(r#"{{"result":"{result}","item":{item}}}"#))
}

fn list(items: &[String]) -> Step {
    let items = items.join(",");
    ok(&format!(
        r#"{{"today":{{"due":1,"new":1,"left":2,"later":0}},"items":[{items}]}}"#
    ))
}

fn deck(ids: &[i64]) -> String {
    let cards: Vec<String> = (ids.iter())
        .map(|i| {
            let word = item(*i, &format!("w{i}"), "");
            format!(
                r#"{{"key":"word:{i}","kind":"word","heading":"w{i}",
                "next":{{"again":1,"hard":3,"good":5}},"word":{word}}}"#
            )
        })
        .collect();
    let left = ids.len();
    format!(
        r#"{{"today":{{"due":{left},"new":0,"left":{left},"later":0}},"cards":[{}]}}"#,
        cards.join(",")
    )
}

fn names(c: &BookCache) -> Vec<String> {
    let v = c.words().view();
    v.items.iter().map(|i| i.word.clone()).collect()
}

fn session(c: &BookCache) -> Session {
    c.words().view().session.clone().unwrap_or_default()
}

fn keys(c: &BookCache) -> Vec<String> {
    session(c).cards.into_iter().map(|c| c.key).collect()
}

fn body(req: &str) -> serde_json::Value {
    serde_json::from_str(&req[req.find('{').unwrap()..]).unwrap()
}

/// 存的都送到了、沒有要說的
fn all_sent() -> Synced {
    Synced {
        moved: true,
        ..Synced::default()
    }
}

/// 查一個字回的
fn look(word: &str, zh: &str) -> Step {
    ok(&format!(
        r#"[{{"word":"{word}","senses":[{{"id":"d1","from":"dict","zh":["{zh}"]}}]}}]"#
    ))
}

fn unsure(text: &str, start: i64) -> Draft {
    let line = draft(text, start).body.line;
    Draft::unsure(text, Lookup::default(), "", line)
}

fn said(req: &str) -> String {
    body(req)["word"].as_str().unwrap_or_default().into()
}

fn added(s: Option<Stored>) -> String {
    match s {
        Some(Stored::Added(id) | Stored::Line(id)) => id,
        s => panic!("{s:?}"),
    }
}

#[test]
fn 斷網存的馬上看得到_關掉重開還在_連上照順序送_同一個編號() {
    let c = cache("offline");
    let w = c.words();
    let off = offline();
    w.bind(&off);
    let first = added(w.save(&off, draft("thrilled", 100)));
    added(w.save(&off, draft("token", 200)));
    let more = w.save(&off, draft("Thrilled", 300));
    assert!(matches!(more, Some(Stored::Line(_))));
    assert_eq!(w.save(&off, draft("token", 200)), Some(Stored::Same));
    let r = w.sync(&off);
    assert!(r.err.is_some() && r.left == 3 && !r.login, "{r:?}");
    assert_eq!(names(&c), ["token", "thrilled"]);
    let t = w.view().today;
    assert_eq!((t.new, t.left), (2, 2), "今天的張數算到還沒送的新字");
    // 還沒送到的也能改意思
    let temp = w.view().has("thrilled").unwrap().clone();
    assert!(temp.id < 0 && temp.lines.len() == 2);
    w.write_zh(&off, temp.id, "很興奮");

    let two = r#","lines":[{"id":1},{"id":2}]"#;
    let (base, h) = serve(vec![
        saved("added", &item(57, "thrilled", "")),
        saved("added", &item(58, "token", "")),
        saved("line_added", &item(57, "thrilled", two)),
        ok(&item(57, "thrilled", r#","zh":"很興奮","zh_from":"user""#)),
        list(&[item(58, "token", ""), item(57, "thrilled", "")]),
    ]);
    let api = client(&base);
    let c = moved(c, &api);
    assert_eq!(names(&c), ["token", "thrilled"], "關掉再開還在");
    assert_eq!(c.words().sync(&api), all_sent());
    let q = h.join().unwrap();
    // 斷網時送過一次，重送用同一個編號
    assert_eq!(body(&q[0])["client_id"], first.as_str());
    let said: Vec<_> = q[..3].iter().map(|r| body(r)["word"].clone()).collect();
    assert_eq!(said, ["thrilled", "token", "Thrilled"]);
    let patch = "PATCH /knowledge/words/mine/57 ";
    assert!(q[3].starts_with(patch), "{}", q[3]);
    assert!(q[4].starts_with("GET /knowledge/words/mine"));
    assert_eq!(c.words().view().waiting, 0);
}

#[test]
fn 後端不收的丟掉說原因_後面的照送_五百和沒登入留著() {
    let c = cache("bad");
    let off = offline();
    c.words().bind(&off);
    c.words().save(&off, draft("bad", 0));
    c.words().save(&off, draft("good", 1));
    let bad = c.words().view().has("bad").unwrap().id;
    c.words().write_zh(&off, bad, "不好");
    let (base, h) = serve(vec![
        code("401 Unauthorized", "{}"),
        code("500 Internal Server Error", "{}"),
        saved("added", &item(9, "good", "")),
        code("422 Unprocessable Entity", r#"{"detail":"word 太長"}"#),
    ]);
    let api = client(&base);
    let c = moved(c, &api);
    let r = c.words().push(&api);
    assert!(r.left == 3 && r.login && r.halt, "{r:?}");
    let r = c.words().push(&api);
    assert!(
        r.left == 2 && !r.halt && r.err.is_some() && r.dropped.is_empty(),
        "{r:?}"
    );
    assert_eq!(names(&c), ["bad", "good"]);
    let r = c.words().push(&api);
    assert_eq!((r.left, r.err), (0, None));
    // 跟著它的改意思也不送
    assert_eq!(r.dropped, ["「bad」沒存成：word 太長"]);
    assert_eq!(h.join().unwrap().len(), 4);
    assert_eq!(names(&c), ["good"]);
}

#[test]
fn 還沒有這個功能的後端_存的留著等它() {
    let c = cache("old");
    let (base, h) = serve(vec![code("404 Not Found", r#"{"detail":"Not Found"}"#)]);
    let api = client(&base);
    c.words().bind(&api);
    c.words().save(&api, draft("a", 1));
    let r = c.words().push(&api);
    assert!(
        r.left == 1 && r.dropped.is_empty() && r.err.is_some(),
        "{r:?}"
    );
    h.join().unwrap();
}

/// 收回比存先到（cancelled）、重送時那個字已經刪了：後端回 `item: null`。不是格式錯，也不能一直重送
#[test]
fn 後端回沒有卡_先放的那張拿掉_不重送_後面的照送() {
    let c = cache("null");
    let (base, h) = serve(vec![
        saved("cancelled", "null"),
        saved("added", "null"),
        saved("line_added", "null"),
        saved("added", &item(8, "keep", "")),
        list(&[item(8, "keep", "")]),
    ]);
    let api = client(&base);
    let w = c.words();
    w.bind(&api);
    for (n, s) in ["a", "b", "b", "keep"].iter().enumerate() {
        w.save(&api, draft(s, n as i64));
    }
    let a = w.view().has("a").unwrap().id;
    w.write_zh(&api, a, "跟著它的不用送");
    assert_eq!(names(&c), ["keep", "b", "a"]);
    assert_eq!(w.sync(&api), all_sent());
    assert_eq!(names(&c), ["keep"]);
    assert_eq!(h.join().unwrap().len(), 5);
    // 畫面還拿著舊編號：沒了的改不動，不會送一筆找不到的
    w.write_zh(&api, a, "x");
    assert_eq!(w.view().waiting, 0);
}

#[test]
fn 復原存_沒送過的直接拿掉_送過的叫後端收回_只多一句的不刪整張() {
    let c = cache("unsave");
    let off = offline();
    let w = c.words();
    w.bind(&off);
    let id = added(w.save(&off, draft("a", 1)));
    w.unsave(&off, &id);
    assert_eq!((names(&c).len(), w.view().waiting), (0, 0));

    let line = r#"{"id":1,"video_id":"v1","start_ms":1}"#;
    let one = format!(r#","lines":[{line}]"#);
    let two = format!(r#","lines":[{line},{{"id":2,"video_id":"v1","start_ms":2}}]"#);
    let (base, h) = serve(vec![
        saved("added", &item(5, "a", &one)),
        saved("line_added", &item(5, "a", &two)),
        ok("{}"),
        ok("{}"),
    ]);
    let api = client(&base);
    let c = moved(c, &api);
    let w = c.words();
    let a = added(w.save(&api, draft("a", 1)));
    let temp = w.view().items[0].id;
    w.push(&api);
    // 拿著先給的編號也找得到後端給的那張
    assert_eq!(w.view().item(temp).map(|i| i.id), Some(5));
    let b = added(w.save(&api, draft("a", 2)));
    w.push(&api);
    w.unsave(&api, &b);
    let lines = || w.view().items.first().map(|i| i.lines.len());
    assert_eq!(lines(), Some(1), "只拿掉那句");
    w.push(&api);
    assert_eq!(lines(), Some(1));
    w.unsave(&api, &a);
    assert_eq!(lines(), None);
    w.push(&api);
    assert!(names(&c).is_empty());
    let q = h.join().unwrap();
    let want = format!("DELETE /knowledge/words/mine?client_id={a}");
    assert!(q[3].starts_with(&want), "{}", q[3]);
}

/// 斷網存、改意思、按復原：改意思跟著沒了，不會拿先給的編號去問後端
#[test]
fn 還沒送就復原_跟著的改意思也拿掉_同一個字還有別句就留著() {
    let c = cache("unsave-edit");
    let off = offline();
    let w = c.words();
    w.bind(&off);
    let id = added(w.save(&off, draft("a", 1)));
    w.write_zh(&off, w.view().items[0].id, "我寫的");
    w.unsave(&off, &id);
    assert_eq!((names(&c).len(), w.view().waiting), (0, 0));

    let id = added(w.save(&off, draft("b", 1)));
    added(w.save(&off, draft("b", 2)));
    w.write_zh(&off, w.view().items[0].id, "我寫的");
    w.unsave(&off, &id);
    assert_eq!((names(&c).len(), w.view().waiting), (1, 2));
    assert_eq!(w.view().items[0].zh, "我寫的");
}

/// 正在送的時候按復原：後端可能已經收到，要叫它收回，不能只在這台拿掉
#[test]
fn 正在送的時候復原_還是叫後端收回() {
    let c = Arc::new(cache("unsave-late"));
    let (c2, back) = (c.clone(), Arc::new(Mutex::new(None::<(Client, String)>)));
    let back2 = back.clone();
    let (resp, _) = saved("added", &item(5, "a", ""));
    let undo = move || {
        let (api, id) = back2.lock().unwrap().take().unwrap();
        c2.words().unsave(&api, &id);
    };
    let (base, h) = serve(vec![(resp, Box::new(undo)), ok("{}")]);
    let api = client(&base);
    let w = c.words();
    w.bind(&api);
    let id = added(w.save(&api, draft("a", 1)));
    *back.lock().unwrap() = Some((client(&base), id.clone()));
    let r = w.push(&api);
    assert_eq!((names(&c).len(), r.left), (0, 0));
    let want = format!("DELETE /knowledge/words/mine?client_id={id}");
    assert!(h.join().unwrap()[1].starts_with(&want));
}

/// 斷網存 running、再存 run：連上後 running 先併到 run 那張、再換成後端的編號。
/// 畫面手上還是最早那個編號，改意思和刪掉都要對得到
#[test]
fn 編號換了兩次_拿最早的還是同一張() {
    let c = cache("twice");
    let off = offline();
    let w = c.words();
    w.bind(&off);
    added(w.save(&off, unsure("running", 100)));
    let first = w.view().items[0].id;
    added(w.save(&off, draft("run", 200)));
    // 不關 App 就連上：這台記的人換成假後端那個
    let (base, h) = serve(vec![
        look("run", "跑"),
        saved("added", &item(7, "run", "")),
        saved("line_added", &item(7, "run", "")),
        ok(&item(7, "run", r#","zh":"我寫的","zh_from":"me""#)),
        ok("{}"),
    ]);
    let api = client(&base);
    w.lock().state.who = who(&api);
    assert_eq!(w.push(&api).left, 0);
    assert_eq!(w.view().item(first).map(|i| i.id), Some(7));
    w.write_zh(&api, first, "我寫的");
    assert_eq!(w.push(&api).left, 0);
    w.take(&api, first);
    assert_eq!(w.push(&api).left, 0);
    assert!(names(&c).is_empty());
    let q = h.join().unwrap();
    assert!(
        q[3].starts_with("PATCH /knowledge/words/mine/7"),
        "{}",
        q[3]
    );
    assert!(
        q[4].starts_with("DELETE /knowledge/words/mine/7"),
        "{}",
        q[4]
    );
}

#[test]
fn 刪掉的_後端也說沒有就算刪了_改的那張不在就從清單拿掉() {
    let c = cache("gone");
    let none = || code("404 Not Found", r#"{"detail":"沒有"}"#);
    let (base, h) = serve(vec![
        list(&[item(1, "a", ""), item(2, "b", ""), item(3, "c", "")]),
        none(),
        none(),
    ]);
    let api = client(&base);
    let w = c.words();
    w.bind(&api);
    w.sync(&api);
    w.take(&api, 1);
    assert_eq!(names(&c), ["b", "c"]);
    w.pick(&api, 2, vec!["s1".into()]);
    let r = w.push(&api);
    assert_eq!((r.dropped, r.left), (vec!["這張已經刪掉了".into()], 0));
    assert_eq!(names(&c), ["c"]);
    h.join().unwrap();
    // 清單存在這台：斷網再開還看得到
    assert_eq!(names(&reopen(c)), ["c"]);
}

#[test]
fn 登出全清掉_送到一半登出的不寫回來_換帳號不送上一個人的() {
    let c = Arc::new(cache("who"));
    let c2 = c.clone();
    let (resp, _) = saved("added", &item(1, "a", ""));
    let (base, h) = serve(vec![(resp, Box::new(move || c2.clear().unwrap()))]);
    let api = client(&base);
    let w = c.words();
    w.bind(&api);
    w.save(&api, draft("a", 1));
    w.save(&api, draft("b", 2));
    let r = w.sync(&api);
    assert_eq!((names(&c).len(), r.left), (0, 0));
    assert_eq!(h.join().unwrap().len(), 1, "第二筆不送");
    assert!(!c.dir().join(STATE).exists() && !c.dir().join(LIST).exists());
    // 拿到過的清單也是他的東西：登出就刪
    w.bind(&api);
    fs::write(c.dir().join(LIST), "{}").unwrap();
    c.clear().unwrap();
    assert!(!c.dir().join(LIST).exists());
    // 登出後舊的 Client 還想存：不收
    assert_eq!(w.save(&api, draft("c", 3)), None);
    // 換人（同一站、別把金鑰）
    w.bind(&api);
    w.save(&api, draft("mine", 1));
    let other = Client::new(&base, Some(Token("other".into()))).unwrap();
    assert_eq!(w.save(&other, draft("x", 1)), None);
    w.bind(&other);
    assert_eq!((names(&c).len(), w.view().waiting), (0, 0));
    // 同一個人重開 App 不清
    w.save(&other, draft("x", 1));
    w.bind(&other);
    assert_eq!(names(&c), ["x"]);
}

#[test]
fn 複習_忘了的最後再出_關掉再開停在原位_評分帶編號和時間() {
    let c = cache("review");
    let graded = |due: &str, days: u32| {
        ok(&format!(
            r#"{{"prev_due":"p","due":"{due}","interval_days":{days},"applied":true}}"#
        ))
    };
    let (base, h) = serve(vec![
        ok(&deck(&[1, 2, 3])),
        // 帶時區的、舊的只有日期的都讀得懂
        graded("2026-12-28T00:00:00+08:00", 1),
        graded("2027-02-01", 30),
        // 重開後再拿：後端只剩 3，多了新到期的 4
        ok(&deck(&[3, 4])),
    ]);
    let api = client(&base);
    let w = c.words();
    w.bind(&api);
    w.set_open(&api, true);
    assert_eq!(w.deal(&api, None), Synced::default());
    assert_eq!(w.view().left(), 3);
    w.flip(&api);
    w.grade(&api, Grade::Again);
    assert_eq!(keys(&c), ["word:2", "word:3", "word:1"]);
    let s = session(&c);
    assert!(!s.shown && s.cards[2].again && s.cards[2].next(Grade::Good).is_none());
    assert_eq!(s.cards[0].next(Grade::Good).as_deref(), Some("5 天後"));
    w.flip(&api);
    w.grade(&api, Grade::Good);
    w.flip(&api);
    // 關掉再開：第三張、翻面後、還在複習畫面
    let c = reopen(c);
    let s = session(&c);
    assert_eq!(s.card().unwrap().key, "word:3");
    assert_eq!((s.shown, s.open, s.done), (true, true, 1));
    c.words().bind(&api);
    c.words().deal(&api, None);
    // 正在看的不動、忘了的還在最後、新的排在它前面、評過的不回來
    assert_eq!(keys(&c), ["word:3", "word:4", "word:1"]);
    assert!(session(&c).shown);
    let q = h.join().unwrap();
    let get = "GET /knowledge/wiki/review?words=only";
    assert!(q[0].starts_with(get), "{}", q[0]);
    let (a, b) = (body(&q[1]), body(&q[2]));
    assert_eq!(
        (a["key"].as_str(), a["grade"].as_str()),
        (Some("word:1"), Some("again"))
    );
    assert_ne!(a["client_id"], b["client_id"]);
    assert!(a["graded_at"].as_str().unwrap().ends_with('Z'));
}

#[test]
fn 斷網照樣複習_評過的不再出_復原沒送的直接收回() {
    let c = cache("review-off");
    let (base, h) = serve(vec![
        ok(&deck(&[1, 2])),
        code("503 Service Unavailable", "{}"),
        // 評分沒送成照樣拿得到牌：後端不知道評過，還給那張
        ok(&deck(&[1, 2])),
        ok(r#"{"applied":true}"#),
        ok(&deck(&[2])),
    ]);
    let api = client(&base);
    let w = c.words();
    w.bind(&api);
    w.deal(&api, None);
    w.flip(&api);
    w.grade(&api, Grade::Hard);
    w.undo(&api);
    assert_eq!(
        (keys(&c).join(" "), w.view().waiting),
        ("word:1 word:2".into(), 0)
    );
    let s = session(&c);
    assert!(s.shown && !s.can_undo() && s.done == 0);
    w.grade(&api, Grade::Good);
    let r = w.deal(&api, None);
    assert!(r.err.is_some() && r.left == 1 && !r.halt);
    assert_eq!(keys(&c), ["word:2"]);
    assert_eq!(w.view().today.left, 1, "評過的不算");
    assert_eq!(w.deal(&api, None), Synced::default());
    assert_eq!(keys(&c), ["word:2"]);
    let q = h.join().unwrap();
    // 重送同一個編號
    assert_eq!(body(&q[1])["client_id"], body(&q[3])["client_id"]);
}

#[test]
fn 復原送過的評分_後來又複習過就說不能_不再出的照原本的到期日放回() {
    let c = cache("undo");
    let (base, h) = serve(vec![
        ok(&deck(&[1, 2])),
        ok(r#"{"applied":true}"#),
        code("409 Conflict", r#"{"detail":"x"}"#),
        ok(r#"{"prev_due":"2026-12-30T00:00:00+08:00"}"#),
        ok("{}"),
        code("404 Not Found", "{}"),
    ]);
    let api = client(&base);
    let w = c.words();
    w.bind(&api);
    w.deal(&api, None);
    w.grade(&api, Grade::Again);
    w.push(&api);
    w.undo(&api);
    // 忘了再出的那張收回來，不會有兩張
    assert_eq!(keys(&c), ["word:1", "word:2"]);
    assert_eq!(w.push(&api).dropped, ["這張後來又複習過，不能復原"]);
    w.grade(&api, Grade::Retire);
    assert_eq!(keys(&c), ["word:2"]);
    w.push(&api);
    w.undo(&api);
    w.push(&api);
    // 這張別台刪掉了：說一聲、從牌裡拿掉
    w.grade(&api, Grade::Again);
    assert_eq!(w.push(&api).dropped, ["這張已經刪掉了"]);
    assert_eq!(keys(&c), ["word:2"]);
    let q: Vec<_> = h.join().unwrap()[1..].iter().map(|r| body(r)).collect();
    assert_eq!(q[1]["grade"], "undo");
    assert_eq!(q[1]["client_id"], q[0]["client_id"]);
    assert_eq!(q[3]["grade"], "unretire");
    assert_eq!(q[3]["prev_due"], "2026-12-30T00:00:00+08:00");
}

#[test]
fn 複習到一半_別台刪掉複習過的拿掉_忘了的和多拿的留著() {
    let c = cache("elsewhere");
    let far = r#","state":"learning","due":"2099-01-01T00:00:00+08:00""#;
    let it = |id: i64, more: &str| {
        item(id, &format!("w{id}"), more).replace(r#""state":"new","state""#, r#""state""#)
    };
    // 1 忘了要再出、2 別台刪掉、3 別台複習過、4 照舊、5 多拿的（本來就還沒到期）
    let mut d: serde_json::Value = serde_json::from_str(&deck(&[1, 2, 3, 4, 5])).unwrap();
    d["cards"][4]["word"]["state"] = "learning".into();
    d["cards"][4]["word"]["due"] = "2099-01-01T00:00:00+08:00".into();
    let (base, h) = serve(vec![
        ok(&d.to_string()),
        ok(r#"{"applied":true}"#),
        list(&[it(1, far), it(3, far), it(4, ""), it(5, far)]),
    ]);
    let api = client(&base);
    let w = c.words();
    w.bind(&api);
    w.deal(&api, Some(10));
    w.grade(&api, Grade::Again);
    w.flip(&api);
    assert_eq!(w.sync(&api), Synced::default());
    assert_eq!(keys(&c), ["word:4", "word:5", "word:1"]);
    assert!(!session(&c).shown, "換了一張要從正面開始");
    h.join().unwrap();
}

#[test]
fn 複習到一半例句和圖做好了_手上那張也換_關掉再開還在() {
    let done = r#","examples":[{"en":"A w1.","zh":"一","from":"editor"}],
        "illustration":{"title":"w1","image":"/static/w1.webp"},"making":[],
        "song":{"url":"/static/s.mp3","credit":{"text":"ACE Music","url":"https://acemusic.ai"}}"#;
    let wait = r#","making":["examples","picture"]"#;
    let (base, h) = serve(vec![
        ok(&deck(&[1, 2])),
        list(&[item(1, "w1", wait), item(2, "w2", "")]),
        list(&[item(1, "w1", done), item(2, "w2", "")]),
    ]);
    let c = cache("dress");
    let api = client(&base);
    c.words().bind(&api);
    c.words().deal(&api, None);
    c.words().flip(&api);
    c.words().sync(&api);
    let now = |c: &BookCache| session(c).card().unwrap().word.clone().unwrap();
    assert!(now(&c).writing() && now(&c).drawing());
    c.words().sync(&api);
    let w = now(&c);
    assert!(!w.again(0) && w.illustration.is_some());
    assert!(w.song.is_some());
    assert_eq!((w.more().len(), session(&c).shown), (1, true));
    let c = reopen(c);
    let v = c.words().view();
    assert_eq!(v.item(1).unwrap().illustration, w.illustration);
    assert_eq!(v.item(1).unwrap().more(), w.more());
    assert_eq!(now(&c), w);
    h.join().unwrap();
}

#[test]
fn 點字查到的例句和圖比清單新_存過的那張換上_舊的後端沒給不動() {
    let hit = |mine: &str, more: &str| {
        ok(&format!(
            r#"[{{"word":"w1","senses":[{{"zh":["一"],"from":"dict"}}],"mine":{mine}{more}}}]"#
        ))
    };
    let mine = r#"{"id":1,"state":"new"}"#;
    let half = r#","examples":[{"en":"A w1.","from":"video","video_id":"v1","start_ms":5,"end_ms":9}],
        "illustration":null,"making":["picture"]"#;
    let (base, h) = serve(vec![
        list(&[item(1, "w1", ""), item(2, "w2", "")]),
        hit(mine, half),
        hit(mine, ""),
        hit(
            mine,
            r#","song":{"url":"/static/s.mp3","credit":{"text":"A","url":"https://a.b"}}"#,
        ),
        hit("null", r#","examples":[{"en":"別人的","from":"editor"}]"#),
        hit(
            mine,
            r#","examples":3,"illustration":"x","making":["examples"]"#,
        ),
    ]);
    let c = cache("look-dress");
    let api = client(&base);
    c.words().bind(&api);
    c.words().sync(&api);
    let look = || c.words().look(&api, "w1", None, None).unwrap().words;
    let now = || c.words().view().item(1).cloned().unwrap();
    assert_eq!(look()[0].making, ["picture"]);
    let w = now();
    assert_eq!((w.more().len(), w.drawing(), w.writing()), (1, true, false));
    look();
    assert_eq!(now(), w);
    // 只有歌是新的也換
    look();
    let w = now();
    assert!(w.song.is_some());
    look();
    assert_eq!(now(), w);
    // 壞的值當沒有，字照樣查得到
    look();
    assert_eq!((now().more().len(), now().writing()), (0, true));
    let c = reopen(c);
    let v = c.words().view();
    assert!(v.item(1).unwrap().writing() && !v.item(2).unwrap().writing());
    h.join().unwrap();
}

#[test]
fn 隔天的牌換新的_舊的後端給的書的章不收() {
    let mut i = Inner::default();
    let d = |ids: &[i64]| serde_json::from_str::<WordDeck>(&deck(ids)).unwrap();
    i.deal(d(&[1, 2]), 10);
    let s = i.state.session.as_mut().unwrap();
    (s.open, s.done, s.shown) = (true, 5, true);
    i.deal(d(&[7]), 11);
    let s = i.state.session.as_ref().unwrap();
    assert_eq!(s.cards[0].key, "word:7");
    assert_eq!((s.done, s.shown, s.open), (0, false, true));

    let c = cache("chapters");
    let (base, h) = serve(vec![ok(r#"{"cards":[{"key":"books/a#1","heading":"章"},
        {"key":"en:v1#habit","heading":"habit","claims":["習慣"]}]}"#)]);
    let api = client(&base);
    c.words().bind(&api);
    c.words().deal(&api, Some(10));
    assert_eq!(keys(&c), ["en:v1#habit"]);
    let s = session(&c);
    assert_eq!((s.cards[0].zh(), s.cards[0].can_retire()), ("習慣", false));
    assert!(h.join().unwrap()[0].contains("more=10"));
}

#[test]
fn 拿掉再復原_沒送的不送_送過的叫後端放回來_句子進度都在() {
    let c = cache("take");
    let full = |id, word| {
        let more = r#","state":"learning","due":"2027-01-09","saved_at":"2026-12-0","interval_days":5,
            "lines":[{"id":1,"kind":"media","video_id":"v1","start_ms":1,"text":"a"},{"id":2,"kind":"media","video_id":"v2","start_ms":2,"text":"b"}]"#;
        item(id, word, more)
    };
    let (base, h) = serve(vec![
        list(&[full(1, "a"), full(2, "b"), full(3, "c")]),
        ok("{}"),
        ok("{}"),
        list(&[full(1, "a"), full(3, "c")]),
    ]);
    let api = client(&base);
    let w = c.words();
    w.bind(&api);
    w.sync(&api);
    let was = w.view().items.clone();
    // 還沒送就復原：什麼都不用送
    let (i, undo) = w.take(&api, 2).unwrap();
    assert_eq!(say::taken(&i), "b 和它的 2 句從單字庫拿掉了");
    assert_eq!(names(&c), ["a", "c"]);
    assert!(w.unsave(&api, &undo));
    assert_eq!((&w.view().items, w.view().waiting), (&was, 0));
    // 送過了才復原：馬上看得到，叫後端用同一個編號放回來
    let (_, undo) = w.take(&api, 2).unwrap();
    assert_eq!(w.push(&api).left, 0);
    assert_eq!(names(&c), ["a", "c"]);
    assert!(w.unsave(&api, &undo));
    let sort = |mut v: Vec<Item>| {
        v.sort_by_key(|i| i.id);
        v
    };
    assert_eq!(sort(w.view().items.clone()), was);
    let r = w.push(&api);
    assert!(r.moved && r.left == 0, "要再拿一次清單");
    assert_eq!(sort(w.view().items.clone()), was);
    // 同一個復原只能按一次
    assert!(!w.unsave(&offline(), &undo));
    // 後端說放回去了、清單裡卻沒有：要講，不能裝沒事
    let r = w.sync(&api);
    assert_eq!(r.dropped, ["「b」沒放回來，要的話再存一次"]);
    assert_eq!(names(&c), ["a", "c"]);
    let q = h.join().unwrap();
    assert!(
        q[1].contains(&format!("DELETE /knowledge/words/mine/2?client_id={undo}")),
        "{}",
        q[1]
    );
    assert!(
        q[2].contains(&format!("DELETE /knowledge/words/mine?client_id={undo}")),
        "{}",
        q[2]
    );
}

#[test]
fn 斷網剛存的拿掉再復原_改過的意思也回來_還是只存一次() {
    let c = cache("take-new");
    let off = offline();
    let w = c.words();
    w.bind(&off);
    added(w.save(&off, draft("run", 100)));
    let id = w.view().items[0].id;
    w.write_zh(&off, id, "跑");
    let (_, undo) = w.take(&off, id).unwrap();
    assert_eq!((names(&c).len(), w.view().waiting), (0, 0));
    assert!(w.unsave(&off, &undo));
    assert_eq!((&*w.view().items[0].zh, w.view().waiting), ("跑", 2));
    let (base, h) = serve(vec![
        saved("added", &item(7, "run", "")),
        ok(&item(7, "run", "")),
    ]);
    let api = client(&base);
    w.lock().state.who = who(&api);
    assert_eq!(w.push(&api).left, 0);
    let q = h.join().unwrap();
    assert!(q[0].starts_with("POST") && q[1].starts_with("PATCH /knowledge/words/mine/7"));
}

#[test]
fn 存過的字多一句又換意思_句子用存的_意思整組用改的() {
    let c = cache("both");
    let senses =
        r#","zh":"甲","zh_from":"dict","senses":[{"id":"s1","zh":["甲"]},{"id":"s2","zh":["乙"]}]"#;
    let (base, h) = serve(vec![
        list(&[item(1, "w1", senses)]),
        saved("line_added", &item(1, "w1", senses)),
        ok(&item(1, "w1", senses)),
    ]);
    let api = client(&base);
    let w = c.words();
    w.bind(&api);
    w.sync(&api);
    let mut d = draft("w1", 5);
    d.look.senses = w.view().items[0].senses.clone();
    d.body.sense_ids = vec!["s2".into()];
    assert!(matches!(w.save(&api, d), Some(Stored::Line(_))));
    let v = w.view();
    assert_eq!((&*v.items[0].zh, v.items[0].lines.len()), ("乙", 1));
    assert_eq!(w.push(&api).left, 0);
    let q = h.join().unwrap();
    assert!(
        body(&q[1])["sense_ids"].as_array().unwrap().is_empty(),
        "{}",
        q[1]
    );
    // 自己寫過的也一起清掉，挑的才看得到
    assert_eq!(
        body(&q[2]),
        serde_json::json!({ "sense_ids": ["s2"], "zh": "" })
    );
}

#[test]
fn 她說的兩句沒有時間_都存得進去_同一句只存一次() {
    let c = cache("hers");
    let off = offline();
    let w = c.words();
    w.bind(&off);
    let hers = |text: &str| {
        let mut d = draft("lifeline", 0);
        let l = d.body.line.as_mut().unwrap();
        (l.kind, l.start_ms, l.end_ms, l.text) = ("natasha".into(), None, None, text.into());
        d
    };
    added(w.save(&off, hers("One lifeline here.")));
    let two = w.save(&off, hers("Two lifelines here."));
    let Some(Stored::Line(two)) = two else {
        panic!("{two:?}")
    };
    assert_eq!(w.save(&off, hers("One lifeline here.")), Some(Stored::Same));
    let texts = || -> Vec<String> {
        let v = w.view();
        v.items[0].lines.iter().map(|l| l.text.clone()).collect()
    };
    assert_eq!(texts(), ["One lifeline here.", "Two lifelines here."]);
    // 只收回第二句
    w.lock().state.ops[1].tried = true;
    assert!(!w.unsave(&off, &two));
    assert_eq!(texts(), ["One lifeline here."]);
}

#[test]
fn 改意思_正在複習的那張也換_不等後端() {
    let c = cache("mean");
    let senses = r#","zh":"甲","senses":[{"id":"s1","zh":["甲"]},{"id":"s2","zh":["乙"]}]"#;
    let (base, h) = serve(vec![list(&[item(1, "w1", senses)]), ok(&deck(&[1]))]);
    let api = client(&base);
    let w = c.words();
    w.bind(&api);
    w.sync(&api);
    w.deal(&api, None);
    h.join().unwrap();
    w.pick(&api, 1, vec!["s2".into()]);
    let zh = || {
        (
            w.view().items[0].zh.clone(),
            session(&c).cards[0].zh().to_owned(),
        )
    };
    assert_eq!(zh(), ("乙".into(), "乙".into()));
    w.write_zh(&api, 1, " 我的 ");
    assert_eq!(zh().1, "我的");
    w.write_zh(&api, 1, "");
    assert_eq!(zh().0, "甲", "拿掉自己寫的，回到字典的");
    // 同一句再存一次、換了意思：照樣換
    let mut d = draft("w1", 1);
    (d.body.line, d.body.zh) = (None, Some("再換".into()));
    assert_eq!(w.save(&api, d), Some(Stored::Same));
    assert_eq!(zh().1, "再換");
    w.retire(&api, 1, true);
    assert!(w.view().items[0].retired() && keys(&c).is_empty());
}

#[test]
fn 字典還在準備跟字典沒有分得開_後端重開又要再準備() {
    let c = cache("dict");
    let none = |w: &str| ok(&format!(r#"[{{"word":"{w}","senses":[]}}]"#));
    let some = |w: &str| {
        ok(&format!(
            r#"[{{"word":"{w}","senses":[{{"id":"s1","zh":["意思"],"from":"dict"}}]}}]"#
        ))
    };
    let lesson = r#"[{"word":"cue","senses":[{"id":"l1","zh":["提示"],"from":"lesson"}]}]"#;
    let (base, h) = serve(vec![
        // 教材有寫意思：不管字典
        ok(lesson),
        // 還沒載好：試問的那個字也沒有意思
        none("stack"),
        none("time"),
        // 試問時剛好載好：再問一次
        none("stack"),
        some("time"),
        some("stack"),
        // 載好了：沒有就是沒有
        none("zorp"),
        some("time"),
        // 後端更新、重開：又要再載一次，不能說成字典沒有
        none("stack"),
        none("time"),
    ]);
    let api = client(&base);
    let look = |t: &str| c.words().look(&api, t, None, None).unwrap();
    assert!(!look("cue").soon);
    let l = look("stack");
    assert!(l.soon && l.words[0].word == "stack", "先給字，照樣可以存");
    let l = look("stack");
    assert!(!l.soon && l.words[0].senses.len() == 1);
    let l = look("zorp");
    assert!(!l.soon && l.words[0].senses.is_empty());
    assert!(look("stack").soon);
    assert_eq!(h.join().unwrap().len(), 10);
}

/// 按了存、還在查字就關 App：字、原句、位置都在；連上先查到原形和意思再送
#[test]
fn 還沒查到就存_關掉重開還在_連上查到再送_查成有的那張就多一句() {
    let c = cache("unsure");
    let off = offline();
    let w = c.words();
    w.bind(&off);
    added(w.save(&off, unsure("running", 100)));
    added(w.save(&off, draft("run", 200)));
    let c = reopen(c);
    assert_eq!(names(&c), ["run", "running"]);
    let r = c.words().sync(&off);
    assert!(r.left == 2 && r.halt, "{r:?}");

    let line = r#","lines":[{"id":1,"video_id":"v1","start_ms":100}]"#;
    let (base, h) = serve(vec![
        look("run", "跑"),
        saved("added", &item(7, "run", line)),
        saved("line_added", &item(7, "run", line)),
        list(&[item(7, "run", line)]),
    ]);
    let api = client(&base);
    let c = moved(c, &api);
    assert_eq!(c.words().sync(&api), all_sent());
    assert_eq!(names(&c), ["run"]);
    let q = h.join().unwrap();
    // 後端靠那句和那集才知道哪個領域的意思要排前面
    for part in ["text=running", "sentence=a", "video_id=v1", "start_ms=100"] {
        assert!(q[0].contains(part), "{part}：{}", q[0]);
    }
    let one = body(&q[1]);
    assert_eq!(one["word"], "run");
    assert_eq!(one["line"]["start_ms"], 100);
    assert_eq!(one["line"]["surface"], "running");
}

#[test]
fn 查的時候按了復原_就不送() {
    let c = Arc::new(cache("unsure-back"));
    let (id, c2) = (Arc::new(Mutex::new(String::new())), c.clone());
    let id2 = id.clone();
    let (resp, _) = look("run", "跑");
    let api2 = Arc::new(Mutex::new(None::<Client>));
    let api3 = api2.clone();
    let back = move || {
        let api = api3.lock().unwrap().take().unwrap();
        c2.words().unsave(&api, &id2.lock().unwrap());
    };
    let (base, h) = serve(vec![(resp, Box::new(back))]);
    let api = client(&base);
    *api2.lock().unwrap() = Some(client(&base));
    let w = c.words();
    w.bind(&api);
    *id.lock().unwrap() = added(w.save(&api, unsure("running", 1)));
    assert_eq!(w.push(&api), Synced::default());
    assert!(names(&c).is_empty());
    assert_eq!(h.join().unwrap().len(), 1, "只查了，沒有存");
}

#[test]
fn 字典還在準備_先不送那個字_等太久就先送字() {
    let c = cache("unsure-soon");
    let none = || ok(r#"[{"word":"running","senses":[]}]"#);
    let (base, h) = serve(vec![
        none(),
        none(),
        saved("added", &item(2, "other", "")),
        none(),
        none(),
        saved("added", &item(1, "running", "")),
    ]);
    let api = client(&base);
    let w = c.words();
    w.bind(&api);
    w.save(&api, unsure("running", 1));
    w.save(&api, draft("other", 2));
    let r = w.push(&api);
    // 不是出錯，只是還有一件
    assert_eq!((r.left, r.err, r.halt), (1, None, false));
    if let Op::Save { draft, .. } = &mut w.lock().state.ops[0].op {
        draft.ask.as_mut().unwrap().soon = Some(now() - SOON);
    }
    assert_eq!(w.push(&api), all_sent());
    let q = h.join().unwrap();
    assert_eq!(said(&q[5]), "running");
}

/// 牌沒拿到、之後拿清單成了（把原因清掉）：不能變成「做完了」
#[test]
fn 今天的牌沒拿到過_不說做完了() {
    use crate::words::say::no_deck;
    let c = cache("undealt");
    let (base, h) = serve(vec![
        code("500 Internal Server Error", "{}"),
        list(&[item(1, "a", "")]),
        ok(&deck(&[])),
    ]);
    let api = client(&base);
    let w = c.words();
    w.bind(&api);
    w.set_open(&api, true);
    assert!(w.deal(&api, None).err.is_some());
    assert_eq!(w.sync(&api).err, None);
    assert!(no_deck(&session(&c), None).is_some());
    assert_eq!(w.deal(&api, None).err, None);
    assert_eq!(no_deck(&session(&c), None), None);
    // 跨到隔天：昨天做完了不算今天的
    w.lock().state.session.as_mut().unwrap().day -= 1;
    w.set_open(&api, true);
    assert!(no_deck(&session(&c), None).is_some());
    h.join().unwrap();
}

/// 後端對某個字一直出錯：別的字照送、同一個字的不能插隊；下一輪它排最後
#[test]
fn 某個字一直五百_別的字照送_同一個字照順序() {
    let c = cache("stuck");
    let bad = || code("500 Internal Server Error", "{}");
    let (base, h) = serve(vec![
        bad(),
        saved("added", &item(2, "b", "")),
        list(&[item(2, "b", "")]),
        saved("added", &item(3, "c", "")),
        saved("added", &item(1, "a", "")),
        ok(&item(1, "a", r#","zh":"甲""#)),
    ]);
    let api = client(&base);
    let w = c.words();
    w.bind(&api);
    w.save(&api, draft("a", 1));
    let a = w.view().items[0].id;
    w.write_zh(&api, a, "甲");
    w.save(&api, draft("b", 2));
    let r = w.sync(&api);
    assert!(
        r.left == 2 && r.err.is_some() && !r.halt && r.moved,
        "{r:?}"
    );
    assert_eq!(names(&c), ["a", "b"], "清單照拿，沒送成的還在");
    w.save(&api, draft("c", 3));
    assert_eq!(w.push(&api).left, 0);
    let q = h.join().unwrap();
    assert_eq!([said(&q[3]), said(&q[4])], ["c", "a"]);
    assert!(
        q[5].starts_with("PATCH /knowledge/words/mine/1 "),
        "{}",
        q[5]
    );
}

#[test]
fn 連著三個字都出錯_是後端壞了_這一輪先停() {
    let c = cache("down");
    let (base, h) = serve((0..3).map(|_| code("502 Bad Gateway", "{}")).collect());
    let api = client(&base);
    let w = c.words();
    w.bind(&api);
    for (n, s) in ["a", "b", "c", "d"].iter().enumerate() {
        w.save(&api, draft(s, n as i64));
    }
    let r = w.sync(&api);
    assert!(r.left == 4 && r.halt && r.dropped.is_empty(), "{r:?}");
    assert_eq!(h.join().unwrap().len(), 3);
}

/// 帶兩個意思的字
fn latch(ids: [&str; 2], zh: &str) -> String {
    let more = format!(
        r#","zh":"{zh}","zh_from":"dict","zh_picked":true,"senses":[
            {{"id":"{}","zh":["門閂"],"from":"dict"}},
            {{"id":"{}","zh":["閂鎖"],"field":"電腦","from":"dict"}}]"#,
        ids[0], ids[1]
    );
    item(7, "latch", &more)
}

#[test]
fn 意思的編號在後端換過_挑過的字照舊_不變空白() {
    let c = cache("ids");
    let w = c.words();
    let (base, h) = serve(vec![
        list(&[latch(["s1", "s2"], "門閂")]),
        // 挑了、還沒送到，清單先換了編號
        list(&[latch(["a", "b"], "門閂")]),
        // 後端也對不到那個編號了：給空的
        list(&[latch(["a", "b"], "")]),
    ]);
    let api = client(&base);
    w.bind(&api);
    w.sync(&api);
    let zh = || w.view().items[0].zh.clone();
    assert_eq!(zh(), "門閂");
    // 直接換清單、不送：看疊上去的
    w.pick(&api, 7, vec!["s2".into()]);
    assert_eq!(w.view().items[0].means(), [(Some("電腦"), "閂鎖")]);
    let fresh = |w: &Words| {
        let l = api.words_mine().unwrap();
        w.change(&api, |i| i.list = l);
    };
    fresh(w);
    assert_eq!(zh(), "閂鎖");
    // 送完了（這裡直接拿掉），之後清單給空的
    w.change(&api, |i| {
        i.list.items = i.view.items.clone();
        i.state.ops.clear();
    });
    w.sync(&api);
    assert_eq!(zh(), "閂鎖");
    h.join().unwrap();
}
