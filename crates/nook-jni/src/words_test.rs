use super::*;
use std::io::{Read, Write};
use std::sync::Arc;

type Asked = Arc<Mutex<Vec<String>>>;

/// 假後端：記下每次要了什麼，照路徑回
fn serve(f: impl Fn(&str) -> (u16, Value) + Send + 'static) -> (String, Asked) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let site = format!("http://{}", l.local_addr().unwrap());
    let asked = Asked::default();
    let log = asked.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            // 標頭和內容分兩次到：沒讀完就關，對方有時收到的是斷線
            let (mut got, mut buf) = (Vec::new(), [0u8; 8192]);
            let req = loop {
                let n = s.read(&mut buf).unwrap_or(0);
                got.extend_from_slice(&buf[..n]);
                let req = String::from_utf8_lossy(&got).into_owned();
                let low = req.to_ascii_lowercase();
                let len = |h: &str| {
                    h.lines()
                        .find_map(|l| l.strip_prefix("content-length:")?.trim().parse().ok())
                };
                let whole =
                    low.split_once("\r\n\r\n")
                        .is_some_and(|(h, b)| match h.contains("chunked") {
                            true => b.ends_with("0\r\n\r\n"),
                            false => b.len() >= len(h).unwrap_or(0),
                        });
                if n == 0 || whole {
                    break req;
                }
            };
            let first = req.lines().next().unwrap_or("").to_owned();
            let (code, body) = f(&first);
            lock(&log).push(req);
            let body = body.to_string();
            let _ = write!(s, "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    (site, asked)
}

fn ops(v: Value) -> Value {
    act(&v)
}

const S: &str = "😀 We’ll train the loss curve.";

fn play() {
    media::test_play(
        "v1",
        json!({"title": "從零做 GPT", "cues": [[0, 0, "", false, "我們會訓練"], [0, 0, "", true, null], [0, 0, "", false, null]]}),
        vec![
            Cue::from((4000, 2000, S.to_owned(), false)),
            Cue::from((6000, 1000, "Buy it now".to_owned(), true)),
            Cue::from((7000, 1000, "Next line".to_owned(), false)),
        ],
    );
}

/// 點第 `i` 句裡的 `word`，一般模式、正在播那句
fn tap(i: usize, line: &str, word: &str) -> Value {
    let at = u16_at(line, line.find(word).unwrap());
    ops(json!({"do": "open", "i": i, "at": at, "cur": i, "mode": 0, "lesson": false}))
}

fn login(site: &str, key: &str) {
    crate::test_cache();
    crate::set_token(site, Some(key.into())).unwrap();
}

#[test]
fn 只有一般模式正在播的那句點在字上才出小卡() {
    let _g = crate::test_global();
    login("http://127.0.0.1:9", "a");
    play();
    let at = u16_at(S, S.find("loss").unwrap());
    let op = |i: usize, at: usize, cur: i64, mode: i64, lesson: bool| {
        ops(json!({"do": "close"}));
        ops(json!({"do": "open", "i": i, "at": at, "cur": cur, "mode": mode, "lesson": lesson}))
            ["card"]
            == true
    };
    assert!(op(0, at, 0, 0, false));
    // 字的位置照 Kotlin 字串算（表情符號佔兩個）
    let c = see("card", 0, "");
    assert_eq!((&c["word"], &c["i"]), (&json!("loss"), &json!(0)));
    assert_eq!(c["range"], json!([at, at + 4]));
    assert!(!op(0, at, 2, 0, false), "不是正在播的那句：照舊跳過去");
    assert!(!op(0, at, 0, 1, false), "聽寫");
    assert!(!op(0, at, 0, 2, false), "填空");
    assert!(!op(0, at, 0, 0, true), "聽力教材");
    assert!(!op(1, 1, 1, 0, false), "廣告句");
    assert!(!op(0, 0, 0, 0, false), "表情符號不是字");
    assert!(!op(0, 999, 0, 0, false));
    assert!(!op(9, 0, 9, 0, false), "沒有這一句");
    // 小卡開著：同一句再點別的字照樣換（停著的時候可能落在兩句中間）
    assert!(op(0, at, 0, 0, false));
    let r = ops(
        json!({"do": "open", "i": 0, "at": u16_at(S, S.find("curve").unwrap()), "cur": -1, "mode": 0}),
    );
    assert_eq!(
        (&r["card"], &see("card", 0, "")["word"]),
        (&json!(true), &json!("curve"))
    );
    crate::set_token("http://127.0.0.1:9", None).unwrap();
    assert!(see("card", 0, "").is_null(), "登出收掉");
}

#[test]
fn 查字帶那句和位置_領域在前_點了意思存起來_復原收回() {
    let _g = crate::test_global();
    let (site, asked) = serve(|req| match () {
        _ if req.contains("/knowledge/words?") => (
            200,
            json!([
                {"word": "loss", "part_of_speech": "n", "cefr_level": "b1", "ipa": "lɒs", "range": [21, 25], "forms": ["loss"], "senses": [
                    {"id": "p0", "pos": null, "field": "電腦", "zh": ["損失函數"], "from": "dict", "weak": true},
                    {"id": "s1", "pos": "noun", "zh": ["損失"], "from": "dict"}]},
                {"word": "loss curve", "part_of_speech": "phrase", "range": [21, 31], "senses": []},
            ]),
        ),
        _ => (503, json!({})),
    });
    login(&site, "b");
    play();
    tap(0, S, "loss");
    let c = see("card", 0, "");
    assert_eq!((&c["bones"], &c["wait"]), (&json!(true), &json!(true)));
    // 左右各露三個字；兩邊都沒有更遠的了
    assert_eq!((&c["left"], &c["right"]), (&json!(false), &json!(false)));
    assert_eq!(c["near"][0], json!([0, "We’ll", false]));
    assert_eq!(
        (&c["save"], &c["take"]),
        (&json!("加進單字庫"), &Value::Null)
    );
    let old = c["n"].as_i64().unwrap();
    assert_eq!(net(&json!({"do": "look", "n": old}))["again"], false);
    let req = lock(&asked)[0].clone();
    let first = req.lines().next().unwrap().to_owned() + &req;
    assert!(
        first.contains("video_id") && first.contains("v1") && first.contains("sentence"),
        "{first}"
    );
    assert!(
        first.contains("start_ms") && first.contains("4000"),
        "{first}"
    );
    let c = see("card", 0, "");
    assert_eq!(
        (&c["senses"][0]["tag"], &c["senses"][0]["say"]),
        (&json!("電腦"), &json!("損失函數"))
    );
    assert_eq!(
        (&c["senses"][1]["tag"], &c["note"]),
        (&Value::Null, &Value::Null)
    );
    assert_eq!(c["kinds"], json!(["loss", "loss curve"]));
    // 換成片語：句子裡標的跟著換
    ops(json!({"do": "kind", "k": 1}));
    let c = see("card", 0, "");
    assert_eq!(
        (&c["word"], &c["note"]),
        (&json!("loss curve"), &json!(say::NO_SENSE))
    );
    let r = &c["range"];
    assert_eq!(r[1].as_i64().unwrap() - r[0].as_i64().unwrap(), 10);
    ops(json!({"do": "kind", "k": 0}));
    ops(json!({"do": "sense", "k": 0}));
    assert_eq!(see("card", 0, "")["senses"][0]["on"], true);
    let got = ops(json!({"do": "save", "zh": " "}));
    assert_eq!(got["toast"], "loss 已加進單字庫");
    assert!(see("card", 0, "").is_null(), "存了就收掉");
    // 還沒送也看得到，原句、哪一集、中譯都在
    let p = see("page", 0, "");
    assert_eq!(p["rows"][0]["means"], json!([["電腦", "損失函數"]]));
    assert_eq!(
        (&p["held"], &p["rows"][0]["lines"]),
        (&json!("還有 1 筆沒送"), &json!(1))
    );
    let i = see("item", p["rows"][0]["id"].as_i64().unwrap(), "");
    assert_eq!(
        (&i["lines"][0]["text"], &i["lines"][0]["zh"]),
        (&json!(S), &json!("我們會訓練"))
    );
    assert_eq!(
        (&i["sent"], &i["lines"][0]["vid"]),
        (&json!(false), &json!("v1"))
    );
    assert_eq!(
        hits(S),
        [
            u16_at(S, S.find("loss").unwrap()) as i32,
            u16_at(S, S.find("loss").unwrap()) as i32 + 4
        ]
    );
    // 搜尋；沒有的字
    assert_eq!(see("page", 0, "損失")["rows"].as_array().unwrap().len(), 1);
    assert!(see("page", 0, "zzz")["rows"].as_array().unwrap().is_empty());
    // 後端壞了：字還在、說得出還沒送
    let r = net(&json!({"do": "push"}));
    assert_eq!(
        (&r["halt"], &r["login"], &r["dropped"]),
        (&json!(false), &json!(false), &Value::Null),
        "{r}"
    );
    assert_eq!(see("brief", 0, "")["waiting"], 1);
    ops(json!({"do": "unsave", "undo": got["undo"]}));
    assert!(see("page", 0, "")["rows"].as_array().unwrap().is_empty());
    // 上一個字晚回來的查詢不理
    assert_eq!(net(&json!({"do": "look", "n": old}))["again"], false);
    crate::set_token("http://127.0.0.1:9", None).unwrap();
}

#[test]
fn 她的回答點字存那句_存過的能換意思_能拿掉_復原回來() {
    let _g = crate::test_global();
    let (site, _) = serve(|req| match () {
        _ if req.contains("/knowledge/words?") => (
            200,
            json!([{"word": "lifeline", "senses": [
                {"id": "a", "pos": "noun", "zh": ["救生索"], "from": "dict"},
                {"id": "b", "pos": "noun", "zh": ["生命線"], "from": "dict"}]}]),
        ),
        _ => (503, json!({})),
    });
    login(&site, "said");
    let body = "用法：The loan threw the company a lifeline. 那筆貸款救了公司。";
    let at = u16_at(body, body.find("lifeline").unwrap() + 3);
    let tap = |at: usize| {
        let said = json!({"kind": "natasha", "video_id": "v9"});
        ops(json!({"do": "said", "text": body, "at": at, "said": said}))["card"].clone()
    };
    assert_eq!(tap(1), false, "點在中文上");
    let open = || {
        assert_eq!(tap(at), true);
        let c = see("card", 0, "");
        net(&json!({"do": "look", "n": c["n"]}));
        see("card", 0, "")
    };
    let c = open();
    assert_eq!((&c["word"], &c["i"]), (&json!("lifeline"), &Value::Null));
    assert_eq!(c["near"].as_array().unwrap().len(), 4, "旁邊的字也點得到");
    ops(json!({"do": "sense", "k": 0}));
    ops(json!({"do": "save", "zh": ""}));
    let id = see("page", 0, "")["rows"][0]["id"].as_i64().unwrap();
    let l = see("item", id, "")["lines"][0].clone();
    assert_eq!(
        (&l["text"], &l["zh"], &l["source"]),
        (
            &json!("The loan threw the company a lifeline."),
            &json!("那筆貸款救了公司。"),
            &json!("Natasha 說的")
        )
    );
    // 例句再點：帶著是她說的
    assert_eq!(l["said"]["kind"], "natasha");
    // 同一句再點：勾著現在的意思，沒有東西要存；換一個才有鈕
    let c = open();
    assert_eq!(
        (&c["senses"][0]["on"], &c["save"], &c["take"]),
        (&json!(true), &Value::Null, &json!(say::TAKE))
    );
    ops(json!({"do": "sense", "k": 0}));
    ops(json!({"do": "sense", "k": 1}));
    assert_eq!(see("card", 0, "")["save"], "存修改");
    let got = ops(json!({"do": "save", "zh": ""}));
    assert_eq!(got["toast"], "lifeline 的意思改好了");
    let means = || see("page", 0, "")["rows"][0]["means"].clone();
    assert_eq!(means(), json!([[null, "生命線"]]));
    let c = open();
    let got = ops(json!({"do": "take", "id": c["id"]}));
    assert_eq!(got["toast"], "lifeline 從單字庫拿掉了");
    assert!(see("page", 0, "")["rows"].as_array().unwrap().is_empty());
    let back = ops(json!({"do": "unsave", "undo": got["undo"]}));
    assert_eq!(back["toast"], say::undone(true));
    assert_eq!(means(), json!([[null, "生命線"]]));
    assert_eq!(
        ops(json!({"do": "explain", "text": "a\n b"}))["ask"],
        "講解這段：「a b」"
    );
    ops(json!({"do": "close"}));
    crate::set_token("http://127.0.0.1:9", None).unwrap();
}

#[test]
fn 字典準備中會再問_換人就清掉_字表按加號直接存() {
    let _g = crate::test_global();
    let (site, _) = serve(|_| (200, json!([{"word": "train", "senses": []}])));
    login(&site, "c");
    play();
    tap(0, S, "train");
    let n = see("card", 0, "")["n"].clone();
    let r = net(&json!({"do": "look", "n": n}));
    assert_eq!(r["again"], true, "{r} {}", see("card", 0, ""));
    let c = see("card", 0, "");
    assert_eq!(
        (&c["note"], &c["wait"], &c["bones"]),
        (&json!(say::SOON), &json!(true), &json!(false))
    );
    for _ in 2..TRIES {
        assert_eq!(net(&json!({"do": "look", "n": n}))["again"], true);
    }
    assert_eq!(net(&json!({"do": "look", "n": n}))["again"], false);
    assert_eq!(see("card", 0, "")["note"], say::NOT_SOON);
    // 旁邊的字連成片語：重新查
    let k = see("card", 0, "")["near"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w[1] == "the")
        .unwrap()[0]
        .clone();
    ops(json!({"do": "tap", "k": k}));
    let c = see("card", 0, "");
    assert_eq!((&c["word"], c["n"] == n), (&json!("train the"), false));
    assert_eq!(
        ops(json!({"do": "add", "w": "habit"}))["toast"],
        "habit 已加進單字庫"
    );
    assert_eq!(see("brief", 0, "")["waiting"], 1);
    // 同一把再設一次（畫面重建）：留著；換人：全部清掉
    login(&site, "c");
    assert_eq!(see("brief", 0, "")["waiting"], 1);
    login(&site, "d");
    assert_eq!(see("brief", 0, "")["waiting"], 0);
    assert!(see("card", 0, "").is_null());
    assert!(see("page", 0, "")["rows"].as_array().unwrap().is_empty());
    crate::set_token("http://127.0.0.1:9", None).unwrap();
}

#[test]
fn 複習沒翻面不給答案_評分_復原() {
    let _g = crate::test_global();
    let word = |id: i64, w: &str, ask: &str| {
        json!({"key": format!("word:{id}"), "heading": w, "ask": ask, "word": {
            "id": id, "key": format!("word:{id}"), "word": w, "zh": "答案", "senses": [], "state": "learning",
            "lines": [{"id": 1, "kind": "media", "video_id": "v1", "start_ms": 10, "end_ms": 20, "text": format!("It is {w} here"), "zh": "中譯",
                "range": [6, 6 + w.len()], "audio_url": "/static/a.mp3"}]}})
    };
    let deck = json!({"cards": [word(1, "zebra", "cloze"), word(2, "yak", "listen"), word(3, "xylo", "meaning")], "today": {"due": 3, "new": 0, "left": 3}});
    let (site, _) = serve(move |req| match () {
        _ if req.starts_with("GET") && req.contains("review") => (200, deck.clone()),
        _ => (503, json!({})),
    });
    login(&site, "e");
    ops(json!({"do": "review"}));
    let r = net(&json!({"do": "deal"}));
    assert_eq!(r["halt"], false, "{r}");
    let r = see("review", 0, "");
    assert_eq!(
        (&r["open"], &r["left"], &r["card"]["ask"]),
        (&json!(true), &json!(3), &json!("cloze"))
    );
    let raw = r.to_string();
    assert!(raw.contains("______") && raw.contains("中譯"), "{raw}");
    assert!(!raw.contains("zebra") && !raw.contains("答案"), "{raw}");
    assert!(!see("seen", 0, "").to_string().contains("zebra"));
    ops(json!({"do": "flip"}));
    let c = see("review", 0, "")["card"].clone();
    assert_eq!(
        (&c["heading"], &c["means"]),
        (&json!("zebra"), &json!([[null, "答案"]]))
    );
    assert_eq!(
        c["lines"][0]["clip"],
        json!([format!("{site}/static/a.mp3"), 10, 20])
    );
    assert_eq!(c["grades"][2][0], "good");
    ops(json!({"do": "grade", "g": "good"}));
    let r = see("review", 0, "");
    assert_eq!(
        (&r["done"], &r["undo"], &r["card"]["ask"]),
        (&json!(1), &json!(true), &json!("listen"))
    );
    // 只聽的：句子有給（按「看句子」才畫），不說考哪個字
    assert!(r["card"]["line"]["at"].is_null() && r["card"]["heading"].is_null());
    ops(json!({"do": "undo"}));
    let r = see("review", 0, "");
    assert_eq!(
        (&r["done"], &r["card"]["heading"]),
        (&json!(0), &json!("zebra"))
    );
    ops(json!({"do": "leave"}));
    assert_eq!(see("brief", 0, "")["open"], false);
    crate::set_token("http://127.0.0.1:9", None).unwrap();
}

#[test]
fn 例句和圖_單字頁和翻面才有_圖照名字拿() {
    let _g = crate::test_global();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 5"><rect width="8" height="5" fill="red"/></svg>"#;
    let word = |id: i64, more: Value| {
        let mut w = json!({"id": id, "key": format!("word:{id}"), "word": format!("w{id}"), "zh": "答案", "senses": [], "state": "learning", "lines": []});
        w.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        w
    };
    let items = [
        word(
            1,
            json!({"examples": [{"en": "One w1.", "zh": "一", "range": [4, 6], "from": "editor"}], "illustration": {"title": "w1：圖說", "svg": svg}}),
        ),
        word(
            2,
            json!({"examples": [], "illustration": {"title": "x", "image": "/static/w2.webp"}, "making": ["examples"]}),
        ),
        word(3, json!({"making": ["examples", "picture"]})),
    ];
    let card = json!({"key": "word:1", "heading": "w1", "ask": "meaning", "word": items[0]});
    let (deck, list) = (
        json!({"cards": [card], "today": {"left": 1}}),
        json!({"today": {"left": 1}, "items": items}),
    );
    let (site, _) = serve(move |req| match () {
        _ if req.contains("review") => (200, deck.clone()),
        _ if req.contains("/words/mine") => (200, list.clone()),
        _ => (503, json!({})),
    });
    login(&site, "f");
    assert_eq!(net(&json!({"do": "sync"}))["halt"], false);
    let one = see("item", 1, "");
    assert_eq!(
        (&one["examples"][0]["text"], &one["examples"][0]["at"]),
        (&json!("One w1."), &json!([4, 6]))
    );
    assert_eq!(
        (&one["pic"]["what"], &one["busy"], &one["write"]),
        (&json!("w1：圖說"), &json!(0), &Value::Null)
    );
    let key = |v: &Value| v["pic"]["key"].as_i64().unwrap();
    let png = figure(key(&one), 80, 80).unwrap();
    assert!(png.starts_with(b"\x89PNG"));
    // 沒有這張是空的；後端拿不到是 None，之後再試
    assert_eq!(figure(1, 80, 80), Some(vec![]));
    let two = see("item", 2, "");
    assert_eq!(figure(key(&two), 80, 80), None);
    assert_eq!(
        (&two["write"], &two["draw"], &two["busy"]),
        (&json!(say::WRITING), &Value::Null, &json!(1))
    );
    let three = see("item", 3, "");
    assert_eq!(
        (&three["pic"], &three["draw"]),
        (&Value::Null, &json!(say::DRAWING))
    );
    // 小卡：存過的字也有
    ops(json!({"do": "word", "w": "w1"}));
    let c = see("card", 0, "");
    assert_eq!((&c["others"][0]["zh"], key(&c)), (&json!("一"), key(&one)));
    ops(json!({"do": "word", "w": "new"}));
    assert!(see("card", 0, "")["pic"].is_null() && see("card", 0, "")["busy"].is_null());
    ops(json!({"do": "close"}));
    // 複習：翻面前沒有圖、沒有例句
    ops(json!({"do": "review"}));
    net(&json!({"do": "deal"}));
    let raw = see("review", 0, "")["card"].to_string();
    assert!(
        !raw.contains("pic") && !raw.contains("One w1") && !raw.contains("答案"),
        "{raw}"
    );
    ops(json!({"do": "flip"}));
    let c = see("review", 0, "")["card"].clone();
    assert_eq!(
        (&c["lines"][0]["text"], key(&c)),
        (&json!("One w1."), key(&one))
    );
    crate::set_token("http://127.0.0.1:9", None).unwrap();
}
