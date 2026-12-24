//! 一顆晶片的旅程（#1148）：同一顆小設計從規格走到送廠，十二站。站的文字、題目、走到哪、答對答錯、隔幾天再考
//! 都在後端（`GET /eda/examples/{id}?panel=journey`），這裡只有型別、送答案和兩邊共用的那幾句字；
//! 電腦和手機畫的是同一份。進度不存在本機。

use std::collections::HashMap;

use serde::Deserialize;

use crate::api::{check, lenient, lenient_one, ApiError, Client, Result};
use crate::links::safe_id;

/// 走完整條流程的那顆設計（後端範例的代號）
pub const EXAMPLE: &str = "counter-4bit";

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Journey {
    /// 今天這一站的 key：接著上次
    #[serde(deserialize_with = "lenient_one")]
    pub now: Option<String>,
    /// 今天該再考一次的題
    #[serde(deserialize_with = "lenient")]
    pub again: Vec<String>,
    #[serde(deserialize_with = "or_default")]
    pub today: Today,
    #[serde(deserialize_with = "lenient")]
    pub stations: Vec<Station>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Today {
    #[serde(deserialize_with = "lenient")]
    pub seen: Vec<String>,
    #[serde(deserialize_with = "lenient")]
    pub wrong: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Station {
    pub key: String,
    pub no: u32,
    pub title: String,
    /// 這一站在做什麼，一句
    pub one: String,
    /// 學完要會什麼
    pub goal: String,
    /// 常見的誤解
    pub myth: String,
    pub note: String,
    /// 這站的題都答對過
    pub done: bool,
    /// App 自己有的互動圖
    #[serde(deserialize_with = "lenient_one")]
    pub game: Option<Game>,
    #[serde(rename = "break", deserialize_with = "lenient_one")]
    pub broken: Option<Break>,
    #[serde(deserialize_with = "lenient")]
    pub labs: Vec<Lab>,
    #[serde(deserialize_with = "lenient")]
    pub read: Vec<Read>,
    /// 還沒有的內容，照實寫
    pub missing: String,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Game {
    /// 自己擺元件，看總線長
    Place,
    /// 迷宮繞線，一步一步走
    Maze,
}

/// 故意弄壞一次：做什麼、會看到什麼、怎麼修
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Break {
    #[serde(rename = "do")]
    pub act: String,
    pub see: String,
    pub fix: String,
}

/// 一題：有 `options` 是選的，沒有是填數字。答案由後端判，這裡不存
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Lab {
    pub id: String,
    /// predict、debug、calc
    pub kind: String,
    pub q: String,
    #[serde(deserialize_with = "lenient")]
    pub options: Vec<String>,
    pub unit: String,
    pub hint: String,
}

impl Lab {
    pub fn kind_label(&self) -> &'static str {
        match self.kind.as_str() {
            "predict" => "先猜猜看",
            "debug" => "找錯",
            "calc" => "算算看",
            _ => "題目",
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Read {
    /// wiki；別的這版還不會開，不畫
    pub kind: String,
    pub slug: String,
    pub title: String,
}

/// 答完、看到哪一站之後，後端算好的進度
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Progress {
    #[serde(deserialize_with = "lenient_one")]
    pub now: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub again: Vec<String>,
    #[serde(deserialize_with = "or_default")]
    pub today: Today,
    /// 做完的站
    #[serde(deserialize_with = "lenient")]
    pub done: Vec<String>,
}

/// 一題的結果
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Verdict {
    pub ok: bool,
    pub why: String,
    #[serde(deserialize_with = "lenient_one")]
    pub journey: Option<Progress>,
    /// 第一次答錯：`why` 換成提示，讓他再想（後端的解說會直接講出答案）
    #[serde(skip)]
    pub hint: bool,
}

/// 送出去的答案：選第幾個（0 起），或填的數字
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Answer {
    Pick(usize),
    Num(f64),
}

impl Verdict {
    pub fn head(&self) -> &'static str {
        match (self.ok, self.hint) {
            (true, _) => "答對了",
            (false, true) => "還不對，再想一次",
            (false, false) => "還不對，看一下為什麼",
        }
    }
}

/// 填的不是數字
pub const NOT_NUMBER: &str = "填一個數字，例如 2.5";

/// 答案沒送成
pub fn not_sent(e: &ApiError) -> String {
    format!("沒送成（{}），再答一次", crate::eda::error_text(e))
}

/// 第 8 站自己擺元件：怎麼玩。`goal` 是總線長的目標
pub fn place_how(goal: usize) -> String {
    format!("點一顆元件拿起來，再點一格放下（那格有別的就交換）。把總線長做到 {goal} 以內")
}

/// 擺到目標了說一句
pub fn place_done(len: usize, goal: usize) -> Option<String> {
    (len <= goal).then(|| format!("做到了：總線長 {len}。線短，訊號就早到，也比較好繞"))
}

/// 第 10 站迷宮繞線：怎麼看
pub const MAZE_HOW: &str = "工具這樣找路：從起點一圈一圈往外標走幾步，碰到終點再照數字倒著走回來。灰色格是別的線和元件佔掉的";

/// 走到第 `step` 步時說的那句：先擴散 `waves` 圈，再退回來，一共 `all` 步
pub fn maze_line(step: usize, waves: usize, all: usize) -> Option<String> {
    if step == 0 {
        None
    } else if step <= waves {
        Some(format!("第 {step} 圈：離起點 {step} 步的格子都標上了"))
    } else if step < all {
        Some("碰到終點了：每次往數字少 1 的格子退，就是最短的路".into())
    } else {
        Some(format!("走完了：這條線最短要 {waves} 步"))
    }
}

/// 填的字變成數字：全形、千分位、後面帶單位都收（`250 ps`、`１６`）；不是數字回 None
pub fn number(s: &str) -> Option<f64> {
    let s: String = (s.trim().chars())
        .map(|c| match c {
            '０'..='９' => char::from(b'0' + (c as u32 - '０' as u32) as u8),
            '．' => '.',
            '－' | '−' => '-',
            c => c,
        })
        .filter(|c| !matches!(c, ',' | '，'))
        .collect();
    let end = (s.char_indices())
        .find(|&(i, c)| !(c.is_ascii_digit() || c == '.' || (c == '-' && i == 0)))
        .map_or(s.len(), |(i, _)| i);
    let rest = s[end..].trim_start();
    // 後面只能是單位，不能又是數字（`1 2`、`3/4` 不猜）
    if rest.chars().any(|c| c.is_ascii_digit() || c == '/') {
        return None;
    }
    s[..end].parse().ok().filter(|n: &f64| n.is_finite())
}

fn or_default<'de, D, T>(d: D) -> std::result::Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    Ok(lenient_one(d)?.unwrap_or_default())
}

impl Journey {
    pub fn find(&self, key: &str) -> Option<usize> {
        self.stations.iter().position(|s| s.key == key)
    }

    /// 今天從第幾站接著走；後端沒說就第一個還沒做完的，全做完回第一站
    pub fn here(&self) -> usize {
        (self.now.as_deref().and_then(|k| self.find(k)))
            .or_else(|| self.stations.iter().position(|s| !s.done))
            .unwrap_or(0)
    }

    /// `做完 3／12 站`
    pub fn progress(&self) -> String {
        let n = self.stations.iter().filter(|s| s.done).count();
        format!("做完 {n}／{} 站", self.stations.len())
    }

    /// 晶片首頁那塊上面的小字
    pub fn line(&self) -> String {
        let due = self.due().len();
        let again = if due > 0 {
            format!(" · 今天再考 {due} 題")
        } else {
            String::new()
        };
        format!("一顆晶片的旅程 · {}{again}", self.progress())
    }

    /// 該再考的題在哪一站（後端給的順序；站裡沒有的不算）
    pub fn due(&self) -> Vec<(usize, &Lab)> {
        (self.again.iter())
            .filter_map(|id| {
                (self.stations.iter().enumerate())
                    .find_map(|(i, s)| Some((i, s.labs.iter().find(|l| &l.id == id)?)))
            })
            .collect()
    }

    /// 後端算好的進度換上
    pub fn apply(&mut self, p: Progress) {
        for s in &mut self.stations {
            s.done = p.done.contains(&s.key);
        }
        (self.now, self.again, self.today) = (p.now, p.again, p.today);
    }

    /// 「跟 Natasha 討論今天的」：問的那句，和跟著送的資料（她看得到的字，一條一件事）
    pub fn ask(&self, at: usize) -> Option<(String, Vec<String>)> {
        let s = self.stations.get(at)?;
        let ask = format!(
            "我們來討論今天的晶片設計：第 {} 站「{}」。先考我兩題，一次問一題，等我答了再補我不懂的；講得好懂一點",
            s.no, s.title
        );
        let mut say = vec![format!("晶片十二站第 {} 站：{}", s.no, s.title)];
        let mut put = |k: &str, v: &str| {
            if !v.is_empty() {
                say.push(format!("{k}：{v}"));
            }
        };
        put("這一站做什麼", &s.one);
        put("學完要會", &s.goal);
        put("常見的誤解（不對的說法）", &s.myth);
        for k in self.today.seen.iter().filter(|k| **k != s.key) {
            if let Some(i) = self.find(k) {
                put("今天也看了", &self.stations[i].title);
            }
        }
        for id in &self.today.wrong {
            if let Some(l) =
                (self.stations.iter()).find_map(|s| s.labs.iter().find(|l| &l.id == id))
            {
                put("今天答錯的題", &l.q);
            }
        }
        Some((ask, say))
    }
}

/// 一次學習的狀態：開著哪一站、這次答了哪些。電腦、手機同一份
#[derive(Debug, Clone, Default)]
pub struct Study {
    pub all: Journey,
    pub at: usize,
    /// 這次答過的題 → 答了什麼、結果
    pub told: HashMap<String, (Answer, Verdict)>,
    /// 送出去第幾次、進度換到第幾次的：先送的晚回來，不蓋掉後送的
    sent: u64,
    seen: u64,
}

impl Study {
    pub fn new(all: Journey) -> Study {
        Study {
            at: all.here(),
            all,
            ..Study::default()
        }
    }

    pub fn station(&self) -> Option<&Station> {
        self.all.stations.get(self.at)
    }

    /// 「給我提示」要給的字；答過的下面就是提示或解說，不用再有
    pub fn hint<'a>(&self, l: &'a Lab) -> Option<&'a str> {
        (!l.hint.is_empty() && !self.told.contains_key(&l.id)).then_some(l.hint.as_str())
    }

    /// 要送一次（答題、換站）：回這次的號碼，回來時交給 [`Study::got`]、[`Study::moved`]
    pub fn send(&mut self) -> u64 {
        self.sent += 1;
        self.sent
    }

    /// 進度回來了
    pub fn moved(&mut self, n: u64, p: Progress) {
        if n > self.seen {
            self.seen = n;
            self.all.apply(p);
        }
    }

    /// 一題的結果回來了
    pub fn got(&mut self, n: u64, lab: &str, a: Answer, mut v: Verdict) {
        if let Some(p) = v.journey.take() {
            self.moved(n, p);
        }
        let first = self.told.get(lab).is_none_or(|(_, old)| old.ok);
        let hint = (self.all.stations.iter().flat_map(|s| &s.labs))
            .find(|l| l.id == lab && !l.hint.is_empty())
            .filter(|_| first && !v.ok);
        if let Some(l) = hint {
            (v.why, v.hint) = (l.hint.clone(), true);
        }
        self.told.insert(lab.to_owned(), (a, v));
    }
}

impl Client {
    /// 十二站；後端還沒有這塊、或這個範例沒有就是 None
    pub fn eda_journey(&self) -> Result<Option<Journey>> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Got {
            #[serde(deserialize_with = "lenient_one")]
            journey: Option<Journey>,
        }
        let path = format!("/api/v1/eda/examples/{EXAMPLE}");
        match self.get_json::<Got>(&path, &[("panel", "journey".into())]) {
            Ok(g) => Ok(g.journey.filter(|j| !j.stations.is_empty())),
            Err(ApiError::Http(404)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// 答一題：對錯、進度都由後端算
    pub fn eda_answer(&self, lab: &str, a: Answer) -> Result<Verdict> {
        safe_id(lab)?;
        let body = match a {
            Answer::Pick(i) => serde_json::json!({ "answer": i }),
            Answer::Num(n) => serde_json::json!({ "answer": n }),
        };
        let path = format!("/api/v1/eda/examples/{EXAMPLE}/labs/{lab}");
        Ok(check(self.post(&path, &body)?)?.body_mut().read_json()?)
    }

    /// 看到哪一站了
    pub fn eda_station(&self, key: &str) -> Result<Progress> {
        safe_id(key)?;
        let path = format!("/api/v1/eda/examples/{EXAMPLE}/journey");
        let body = serde_json::json!({ "at": key });
        Ok(check(self.post(&path, &body)?)?.body_mut().read_json()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Journey {
        serde_json::from_value(serde_json::json!({
            "now": "synth", "again": ["t-hold", "沒有這題"],
            "today": {"seen": ["synth", "timing"], "wrong": ["s-tool"]},
            "stations": [
                {"key": "synth", "no": 5, "title": "合成", "one": "換成真的元件", "goal": "說得出三步", "myth": "只有一種答案",
                 "break": {"do": "拿掉 else", "see": "栓鎖", "fix": "補上"}, "game": null,
                 "labs": [{"id": "s-tool", "kind": "predict", "q": "會一樣嗎？", "options": ["會", "不一定"], "answer": 1, "why": "不該帶", "hint": "想想它認得什麼"}, 7],
                 "read": [{"kind": "wiki", "slug": "a/b", "title": "b"}]},
                {"key": "timing", "no": 6, "title": "時序", "labs": [{"id": "t-hold", "kind": "calc", "q": "幾 ps？", "unit": "ps"}]},
                {"key": "place", "no": 8, "title": "擺位", "game": "place", "done": true},
                {"key": "x", "no": 9, "title": "新的", "game": "沒看過的"}
            ]
        }))
        .unwrap()
    }

    #[test]
    fn 讀得懂_壞的那格略過_不認得的互動當沒有() {
        let j = sample();
        assert_eq!(j.stations.len(), 4);
        assert_eq!(j.stations[0].labs.len(), 1, "不是題的那個丟掉");
        assert_eq!(j.stations[0].broken.as_ref().unwrap().act, "拿掉 else");
        assert_eq!(j.stations[2].game, Some(Game::Place));
        assert_eq!(j.stations[3].game, None);
        assert_eq!(j.here(), 0);
        assert_eq!(j.progress(), "做完 1／4 站");
        let due = j.due();
        assert_eq!(
            (due.len(), due[0].0, due[0].1.id.as_str()),
            (1, 1, "t-hold")
        );
        let bad: Journey =
            serde_json::from_value(serde_json::json!({"now": 3, "today": null, "again": null}))
                .unwrap();
        assert_eq!(bad, Journey::default());
    }

    #[test]
    fn 後端沒說今天哪一站_接第一個沒做完的() {
        let mut j = sample();
        j.now = None;
        j.stations[0].done = true;
        assert_eq!(j.here(), 1);
        j.stations.iter_mut().for_each(|s| s.done = true);
        assert_eq!(j.here(), 0);
        j.now = Some("place".into());
        assert_eq!(j.here(), 2);
    }

    #[test]
    fn 答完換上後端算的進度() {
        let mut s = Study::new(sample());
        let v: Verdict = serde_json::from_value(serde_json::json!({
            "ok": true, "why": "因為",
            "journey": {"now": "timing", "again": [], "today": {"seen": ["synth"], "wrong": []}, "done": ["synth"]}
        }))
        .unwrap();
        let (old, n) = (s.send(), s.send());
        s.got(n, "s-tool", Answer::Pick(1), v);
        assert!(s.all.stations[0].done);
        assert!(!s.all.stations[2].done, "後端沒列的就不是做完");
        assert!(s.all.due().is_empty());
        assert_eq!(s.at, 0, "答完留在這一站");
        assert_eq!(s.told["s-tool"].1.why, "因為");
        // 沒帶進度的（舊後端）不動原本的
        let n = s.send();
        s.got(n, "s-tool", Answer::Pick(0), Verdict::default());
        assert!(s.all.stations[0].done);
        // 先送的晚回來：不把做完的改回去
        s.moved(old, Progress::default());
        assert!(s.all.stations[0].done);
    }

    // mutation：不換成提示 → 第一次答錯就把答案講出來
    #[test]
    fn 第一次答錯給提示_第二次才給解說() {
        let mut s = Study::new(sample());
        let no = || Verdict {
            why: "答案是不一定，因為…".into(),
            ..Verdict::default()
        };
        let say = |s: &mut Study, lab: &str, v: Verdict| {
            let n = s.send();
            s.got(n, lab, Answer::Pick(0), v);
            let v = &s.told[lab].1;
            (v.head(), v.why.clone())
        };
        assert_eq!(
            say(&mut s, "s-tool", no()),
            ("還不對，再想一次", "想想它認得什麼".into())
        );
        assert_eq!(s.hint(&s.all.stations[0].labs[0]), None, "已經給了");
        assert_eq!(
            say(&mut s, "s-tool", no()),
            ("還不對，看一下為什麼", no().why),
            "第二次"
        );
        assert_eq!(
            say(&mut s, "t-hold", no()).1,
            no().why,
            "這題沒有提示就給解說"
        );
        let yes = Verdict { ok: true, ..no() };
        assert_eq!(say(&mut s, "s-tool", yes), ("答對了", no().why));
    }

    // mutation：進度當成包在 journey 裡讀 → 換一站，做完的勾全不見
    #[test]
    fn 換站回的進度不多包一層_答題的包在_journey() {
        use crate::api::tests::{client, reply, serve_many};
        let flat = r#"{"now":"timing","again":["t"],"today":{"seen":["timing"],"wrong":[]},"done":["synth"]}"#;
        let ans = format!(r#"{{"ok":true,"why":"因為","journey":{flat}}}"#);
        let (base, h) = serve_many(vec![
            reply("200 OK", "", flat.as_bytes()),
            reply("200 OK", "", ans.as_bytes()),
        ]);
        let c = client(&base);
        let p = c.eda_station("timing").unwrap();
        assert_eq!(
            (p.now.as_deref(), &p.done[..]),
            (Some("timing"), &["synth".to_owned()][..])
        );
        let v = c.eda_answer("t", Answer::Num(2.5)).unwrap();
        assert_eq!(v.journey, Some(p));
        let sent = h.join().unwrap();
        assert!(sent[0].starts_with("post /api/v1/eda/examples/counter-4bit/journey "));
        assert!(sent[0].contains(r#""at": "timing""#));
        assert!(sent[1].starts_with("post /api/v1/eda/examples/counter-4bit/labs/t "));
        assert!(sent[1].contains(r#""answer": 2.5"#));
    }

    #[test]
    fn 首頁那句_迷宮和擺元件那句() {
        let j = sample();
        assert_eq!(j.line(), "一顆晶片的旅程 · 做完 1／4 站 · 今天再考 1 題");
        assert_eq!(maze_line(0, 9, 19), None);
        assert!(maze_line(9, 9, 19).unwrap().starts_with("第 9 圈"));
        assert!(maze_line(10, 9, 19).unwrap().starts_with("碰到終點"));
        assert_eq!(maze_line(19, 9, 19).unwrap(), "走完了：這條線最短要 9 步");
        assert!(place_done(15, 14).is_none() && place_done(14, 14).is_some());
    }

    #[test]
    fn 給她的話_帶今天看的和答錯的() {
        let (ask, say) = sample().ask(0).unwrap();
        assert!(ask.contains("第 5 站「合成」") && ask.contains("先考我兩題"));
        assert!(say.iter().any(|s| s == "今天也看了：時序"));
        assert!(say.iter().any(|s| s == "今天答錯的題：會一樣嗎？"));
        assert!(!say.iter().any(|s| s.contains("今天也看了：合成")));
        assert!(sample().ask(9).is_none());
    }

    #[test]
    fn 填的數字() {
        for (s, n) in [
            ("250", 250.),
            (" 250 ps ", 250.),
            ("１６", 16.),
            ("1,024", 1024.),
            ("4.6ns", 4.6),
            ("−0.5", -0.5),
        ] {
            assert_eq!(number(s), Some(n), "{s}");
        }
        for s in ["", "ps", "1 2", "3/4", "1.2.3", "-", "inf", "NaN"] {
            assert_eq!(number(s), None, "{s}");
        }
    }
}
