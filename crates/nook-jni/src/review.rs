//! Wiki 每日複習卡（#757，同桌面 wiki/read.rs 的複習）：牌堆、評分、復原的規則在 nook_core::wiki_read，
//! 跟網頁、桌面同一支 /knowledge/wiki/review。這裡留著今天的牌堆，組成 Kotlin 直接畫的樣子；翻面由 Kotlin 記。
//! 會連網。評分、復原在 Kotlin 的 `net` 執行緒照順序叫；打開（[`load`]）自己一條，卡住了能再試。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use jni::objects::{JClass, JString};
use jni::sys::jstring;
use jni::JNIEnv;
use nook_core::api::ApiError;
use nook_core::cache::BookKind;
use nook_core::reader::color_rgb;
use nook_core::wiki_read::{Card, Deck, Grade};
use serde_json::{json, Value};

use crate::{api, api_err, call, fail, lock, string, text, LATE};

/// 剛按「不再出」的那張：saved 是後端收到了（復原時要交回退出前的到期日 due）
struct Retired {
    card: Card,
    saved: bool,
    due: Option<String>,
}

#[derive(Default)]
struct State {
    /// 登出一次加一：拿到一半登出的不放回來
    round: u64,
    deck: Option<Deck>,
    retired: Option<Retired>,
}

/// 打開一次加一：卡住的那次晚回來，不把正在評的牌堆換掉
static ASK: AtomicU64 = AtomicU64::new(0);
static STATE: Mutex<State> = Mutex::new(State {
    round: 0,
    deck: None,
    retired: None,
});

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    f(&mut lock(&STATE))
}

/// 登出、過期：牌堆不留
pub fn forget() {
    with(|s| {
        *s = State {
            round: s.round + 1,
            ..State::default()
        }
    });
}

fn grade_of(id: &str) -> Option<Grade> {
    Some(match id {
        "again" => Grade::Again,
        "hard" => Grade::Hard,
        "good" => Grade::Good,
        "retire" => Grade::Retire,
        _ => return None,
    })
}

/// 翻面後下面那顆：劃線回原書（開得了的格式才給），單字看聽力頁，章看書摘
fn open(c: &Card) -> Value {
    if c.highlight() {
        let Some(s) = c.source.as_ref().filter(|s| !s.is_video()) else {
            return Value::Null;
        };
        let kind = s
            .file_type
            .as_deref()
            .and_then(|f| BookKind::from_ext(&f.to_lowercase()));
        // 從劃的那頁開（同桌面）：PDF 是頁碼，EPUB 是 CFI，openBook 的 from 收這兩種
        let at = c.at.clone().unwrap_or_default();
        let from = at
            .page
            .filter(|p| *p > 0)
            .map(|p| p.to_string())
            .or(at.location.filter(|l| l.starts_with("epubcfi(")));
        return match (kind, s.id.parse::<u64>()) {
            (Some(k), Ok(id)) => json!({
                "label": "回原書",
                "book": { "id": id, "kind": k.ext(),
                    "title": s.name.clone().unwrap_or_else(|| c.book_title.clone()) },
                "from": from,
            }),
            _ => json!({ "label": "回原書", "error": "這本書的格式 App 還打不開，請到網頁看" }),
        };
    }
    if c.page.is_empty() {
        return Value::Null;
    }
    let label = if c.word() {
        "看聽力頁"
    } else {
        "看書摘"
    };
    json!({ "label": label, "page": c.page })
}

fn card(c: &Card) -> Value {
    let kind = if c.highlight() {
        "highlight"
    } else if c.word() {
        "word"
    } else {
        "chapter"
    };
    let ask = if c.highlight() {
        "你劃過的這句。還記得它在講什麼、當時為什麼劃嗎？".to_owned()
    } else if c.word() {
        "上課時沒答對的字。意思是什麼？先說出來再翻面".to_owned()
    } else {
        format!(
            "這章講了哪幾個重點？先自己想（{} 條），再翻面",
            c.claims.len()
        )
    };
    json!({
        "key": c.key, "kind": kind, "book": c.book_title, "heading": c.heading, "new": c.is_new,
        "claims": c.claims, "ask": ask,
        "note": c.note.as_deref().filter(|n| !n.is_empty()).map(|n| format!("筆記：{n}")),
        // 劃線卡左邊那條的顏色（同閱讀器四色）
        "color": c.highlight().then(|| format!("#{:06X}", color_rgb(c.color.as_deref().unwrap_or("yellow")))),
        "sound": c.sound(),
        "retire": c.can_retire(),
        "open": open(c),
    })
}

/// `{"card":{…}|null,"left","words":單字庫還有幾張,"empty":{"title","hint"}|null,"retired":"已移出…"|null,"grades":[{"id","label"}],"retire":"不再出","note"}`；
/// 還沒拿過是 `{"card":null,"empty":null}`
fn view(s: &State, note: Option<String>) -> Value {
    let retired = s.retired.as_ref().map(|r| {
        let c = &r.card;
        let what = if c.highlight() {
            c.claims.first().unwrap_or(&c.heading)
        } else {
            &c.heading
        };
        format!("已移出，之後不會再出：「{what}」")
    });
    let deck = s.deck.as_ref();
    let empty = deck.filter(|d| d.cards.is_empty()).map(|d| {
        if d.pool == 0 {
            json!({ "title": "還沒有複習卡", "hint": "讀過的書才會出卡。先去讀一本，明天這裡就有了" })
        } else {
            json!({ "title": "今天的複習完成了",
                "hint": "明天會再排到期的卡和新卡（書的章最多 5 張、你劃的句子最多 3 條）" })
        }
    });
    json!({
        "card": deck.and_then(|d| d.cards.first()).map(card),
        "left": deck.map_or(0, |d| d.cards.len()),
        "empty": empty,
        // 單字在影音的單字庫複習，這裡只說還有幾張
        "words": deck.map_or(0, |d| d.words_left.unwrap_or(0)),
        "retired": retired,
        "grades": Grade::ALL.map(|g| json!({ "id": format!("{g:?}").to_lowercase(), "label": g.label() })),
        "retire": Grade::Retire.label(),
        "note": note,
    })
}

/// 打開複習：每次重拿今天的（隔天開就是新的一輪）
pub fn load() -> Value {
    let ask = ASK.fetch_add(1, Ordering::SeqCst) + 1;
    let round = with(|s| s.round);
    match api().and_then(|a| a.wiki_review()) {
        Ok(d) => with(|s| {
            if s.round != round {
                return api_err(ApiError::Unauthorized);
            }
            if ASK.load(Ordering::SeqCst) != ask {
                return fail(LATE);
            }
            s.deck = Some(d);
            s.retired = None;
            view(s, None)
        }),
        Err(e) => api_err(e),
    }
}

/// 評第一張（again、hard、good、retire）：先從牌堆拿掉再送；沒送到照樣拿掉，寫一句之後還會再出（同桌面）
pub fn grade(id: &str) -> Value {
    let Some(g) = grade_of(id) else {
        return with(|s| view(s, Some("不認得的評分".into())));
    };
    let (round, c) = with(|s| {
        s.retired = None;
        (s.round, s.deck.as_mut().and_then(|d| d.grade(g)))
    });
    let Some(c) = c else {
        return with(|s| view(s, None));
    };
    let res = api().and_then(|a| a.wiki_grade(&c.key, g));
    if let Err(ApiError::Unauthorized) = res {
        return api_err(ApiError::Unauthorized);
    }
    with(|s| {
        if s.round != round {
            return api_err(ApiError::Unauthorized);
        }
        let note = res
            .as_ref()
            .err()
            .map(|e| format!("剛才那張沒存到，之後還會再出：{e}"));
        if g == Grade::Retire {
            s.retired = Some(Retired {
                card: c,
                saved: res.is_ok(),
                due: res.ok().flatten(),
            });
        }
        view(s, note)
    })
}

/// 復原「不再出」：放回最前面；後端收到過才叫它撤回
pub fn undo() -> Value {
    let (round, r) = with(|s| {
        let r = s.retired.take();
        if let (Some(r), Some(d)) = (&r, s.deck.as_mut()) {
            d.restore(r.card.clone());
        }
        (s.round, r)
    });
    let note = match r {
        Some(r) if r.saved => {
            match api().and_then(|a| a.wiki_unretire(&r.card.key, r.due.as_deref())) {
                Err(ApiError::Unauthorized) => return api_err(ApiError::Unauthorized),
                Err(e) => Some(format!("復原沒存到：{e}")),
                Ok(()) => None,
            }
        }
        _ => None,
    };
    with(|s| {
        if s.round != round {
            return api_err(ApiError::Unauthorized);
        }
        view(s, note)
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiReview<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(load())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiGrade<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    grade_id: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(grade(&string(env, &grade_id)?))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiUndo<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(undo())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{set_token, test_global};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// 照順序回 replies，收下每個請求的第一行和內文
    fn serve(
        replies: Vec<(&'static str, &'static str)>,
    ) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let site = format!("http://{}", l.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            replies
                .into_iter()
                .map(|(status, body)| {
                    let (mut s, _) = l.accept().unwrap();
                    let (mut req, mut buf) = (String::new(), [0; 4096]);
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
                    let (head, body) = req.split_once("\r\n\r\n").unwrap();
                    format!("{} {body}", head.lines().next().unwrap())
                })
                .collect()
        });
        (site, h)
    }

    const DECK: &str = r#"{"pool":4,"cards":[
        {"key":"ch:1","book_title":"期權","heading":"第一章","claims":["甲","乙"],"page":"books/opt/ch1","is_new":true},
        {"key":"hl:9","book_title":"期權","heading":"p.3","claims":["劃的句子"],"kind":"highlight","color":"green","note":"重要",
         "source":{"kind":"book","id":"7","file_type":"PDF","name":"期權入門"},"at":{"page":3}},
        {"key":"en:apple","book_title":"英文課","heading":"apple","claims":["蘋果"],"kind":"word","page":"listen/u1"}]}"#;

    #[test]
    fn 複習_評分_不再出_復原_登出就清() {
        let _g = test_global();
        let (site, h) = serve(vec![
            ("200 OK", DECK),
            ("200 OK", "{}"),                           // good
            ("200 OK", r#"{"prev_due":"2026-12-25"}"#), // retire
            ("200 OK", "{}"),                           // unretire
            ("500 Internal Server Error", "{}"),        // again：沒存到
        ]);
        set_token(&site, Some("k".into())).unwrap();
        let v = load();
        let c = &v["card"];
        assert_eq!(
            (&c["kind"], &c["new"], &v["left"]),
            (&json!("chapter"), &json!(true), &json!(3))
        );
        assert_eq!(c["ask"], "這章講了哪幾個重點？先自己想（2 條），再翻面");
        assert_eq!(
            c["open"],
            json!({"label": "看書摘", "page": "books/opt/ch1"})
        );
        assert_eq!(v["grades"][0], json!({"id": "again", "label": "忘了"}));
        assert_eq!(v["grades"][2]["id"], "good");

        // 記得：拿掉，下一張是劃線卡（回原書帶書號、格式、原書名）
        let v = grade("good");
        let c = &v["card"];
        assert_eq!(
            (&c["kind"], &c["color"], &c["note"]),
            (&json!("highlight"), &json!("#4ADE80"), &json!("筆記：重要"))
        );
        assert_eq!(
            c["open"]["book"],
            json!({"id": 7, "kind": "pdf", "title": "期權入門"})
        );
        assert_eq!(c["open"]["from"], "3");
        assert_eq!(v["left"], 2);

        // 不再出：寫出是哪句，可以復原；復原把退出前的到期日交回
        let v = grade("retire");
        assert_eq!(v["retired"], "已移出，之後不會再出：「劃的句子」");
        assert_eq!(v["card"]["kind"], "word");
        assert_eq!(v["card"]["retire"], false); // 上課沒答對的字不能退出
        let v = undo();
        assert_eq!(
            (&v["card"]["key"], &v["retired"], &v["left"]),
            (&json!("hl:9"), &Value::Null, &json!(2))
        );

        // 忘了：沒送到照樣排到最後，寫一句
        let v = grade("again");
        assert!(v["note"].as_str().unwrap().starts_with("剛才那張沒存到"));
        assert_eq!(
            (&v["card"]["key"], &v["left"]),
            (&json!("en:apple"), &json!(2))
        );
        assert_eq!(grade("nope")["note"], "不認得的評分");

        // 內文是排版過的 JSON：拿掉空白再比
        let reqs: Vec<String> = h
            .join()
            .unwrap()
            .iter()
            .map(|r| r.replace([' ', '\n'], ""))
            .collect();
        assert!(reqs[0].starts_with("GET/") && reqs[0].contains("/knowledge/wiki/review"));
        assert!(reqs[1].contains(r#""grade":"good""#) && reqs[1].contains(r#""key":"ch:1""#));
        assert!(reqs[2].contains(r#""grade":"retire""#));
        assert!(
            reqs[3].contains(r#""grade":"unretire""#)
                && reqs[3].contains(r#""prev_due":"2026-12-25""#)
        );

        set_token("http://127.0.0.1:9", None).unwrap();
        assert_eq!(with(|s| view(s, None))["card"], Value::Null);
    }

    #[test]
    fn 沒有卡_還沒讀過書和今天做完分開講() {
        let s = State {
            deck: Some(Deck {
                words_left: None,
                cards: vec![],
                pool: 0,
            }),
            ..State::default()
        };
        assert_eq!(view(&s, None)["empty"]["title"], "還沒有複習卡");
        let s = State {
            deck: Some(Deck {
                words_left: None,
                cards: vec![],
                pool: 3,
            }),
            ..State::default()
        };
        assert_eq!(view(&s, None)["empty"]["title"], "今天的複習完成了");
        // 單字庫的不在這裡複習，只說還有幾張；舊的後端沒有這欄
        assert_eq!(view(&s, None)["words"], 0);
        let mut s = s;
        s.deck.as_mut().unwrap().words_left = Some(3);
        assert_eq!(view(&s, None)["words"], 3);
        assert_eq!(view(&State::default(), None)["empty"], Value::Null);
    }
}
