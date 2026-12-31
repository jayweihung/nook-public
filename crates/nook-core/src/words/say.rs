//! 單字庫畫面上的字和小判斷：桌面、Android 用同一份，兩邊說的才會一樣。

use std::collections::HashSet;

use super::store::{Session, Stored, View, Words};
use super::{pos_zh, Ask, Item, Line, Lookup, NewLine, Sense, Today, WordCard};
use crate::api::{ApiError, Client};

/// 做完了再來幾張
pub const MORE: u32 = 10;
/// 還沒有字的時候，拿這句教他怎麼存
pub const TRY: &str = "I was thrilled to be asked to speak here.";
/// 挖掉的字畫成這樣：長度固定，不洩漏幾個字母
const HOLE: &str = "______";
/// 一張大約幾秒
const CARD_S: u32 = 10;

/// 清單照字、意思、句子找；`q` 是小寫的
pub fn hits(i: &Item, q: &str) -> bool {
    let has = |s: &str| s.to_lowercase().contains(q);
    q.is_empty()
        || has(&i.word)
        || has(&i.zh)
        || (i.forms.iter()).any(|f| has(f))
        || (i.lines.iter()).any(|l| has(&l.text))
}

/// 「3 張到期、2 個新字，大約 1 分鐘」
fn today_line(n: u32, t: Today) -> String {
    let mut parts = Vec::new();
    // 複習到一半，後端算的到期、新字跟手上剩的對不起來就不寫
    if t.due + t.new == n {
        if t.due > 0 {
            parts.push(format!("{} 張到期", t.due));
        }
        if t.new > 0 {
            parts.push(format!("{} 個新字", t.new));
        }
    }
    let min = (n * CARD_S).div_ceil(60).max(1);
    match parts.is_empty() {
        true => format!("大約 {min} 分鐘"),
        false => format!("{}，大約 {min} 分鐘", parts.join("、")),
    }
}

/// 單字庫最上面那張：（標題，下面那行，鈕上的字）。鈕是 None：今天沒有了，換成「再來 10 張」
pub fn headline(v: &View) -> (String, String, Option<&'static str>) {
    let n = v.left();
    let s = v.session.as_ref().filter(|s| s.day == super::today());
    let later = |l: u32| format!("另外 {l} 張之後再排");
    if n == 0 {
        // 今天一張都沒做過的（剛存的都排在之後）不說「做完了」
        let title = match s.is_some_and(|s| s.done > 0) {
            true => "今天的做完了",
            false => "今天沒有要複習的",
        };
        let hint = match v.today.later {
            0 => "到期了會自己排進來".into(),
            l => later(l),
        };
        return (title.into(), hint, None);
    }
    let mut hint = today_line(n, v.today);
    if v.today.later > 0 {
        hint += &format!("；{}", later(v.today.later));
    }
    let began = s.is_some_and(|s| s.done > 0 && !s.cards.is_empty());
    let go = if began {
        "接著複習"
    } else {
        "開始複習"
    };
    (format!("今天複習 {n} 張"), hint, Some(go))
}

/// 還沒送出去的、沒更新成的
pub fn note(v: &View, err: Option<&str>) -> Option<String> {
    Some(match (err?, v.waiting) {
        (e, 0) if v.known => format!("沒更新成（{e}），先看上次的"),
        (e, n) if n > 0 => format!("還有 {n} 筆沒送（{e}）。都記在這台，會自己再送"),
        _ => return None,
    })
}

/// 「還有 2 筆沒送」；都送了是 None
pub fn held(v: &View) -> Option<String> {
    (v.waiting > 0).then(|| format!("還有 {} 筆沒送", v.waiting))
}

/// 「/ˈθrɪld/ · 形容詞 · B2」
fn about(ipa: Option<&str>, pos: &str, level: &str) -> String {
    let ipa = ipa.filter(|x| !x.is_empty());
    [
        ipa.map(|x| format!("/{}/", x.trim_matches('/'))),
        Some(pos_zh(pos).to_owned()),
        Some(level.to_uppercase()),
    ]
    .into_iter()
    .flatten()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join(" · ")
}

impl Item {
    pub fn about(&self) -> String {
        about(self.ipa.as_deref(), &self.pos, &self.cefr_level)
    }

    /// 他自己寫的意思；字典、教材來的是空的
    pub fn own(&self) -> &str {
        if self.zh_from == "user" {
            &self.zh
        } else {
            ""
        }
    }

    /// 詳情最下面：下次什麼時候
    pub fn next_line(&self) -> String {
        match (self.state.as_str(), self.when()) {
            ("retired", _) => "不再出了".into(),
            ("new", _) => "還沒複習過".into(),
            (_, w) if w.is_empty() => w,
            (_, w) => format!("下次複習：{w}"),
        }
    }

    /// 小卡上：「已在單字庫 · 明天」
    pub fn had(&self) -> String {
        match self.when() {
            w if w.is_empty() => "已在單字庫".into(),
            w => format!("已在單字庫 · {w}"),
        }
    }

    /// 小卡上：這個字別的句子，最多兩句。`at`：畫面上正在看的那句，不再列
    pub fn others(&self, at: Option<&NewLine>) -> Vec<Line> {
        let mut v = self.sentences();
        v.retain(|l| at.is_none_or(|a| !l.is(a)));
        v.truncate(2);
        v
    }

    /// 這一句存過了；`None` 是沒有句子的字
    pub fn has_line(&self, at: Option<&NewLine>) -> bool {
        at.is_none_or(|a| self.lines.iter().any(|l| l.is(a)))
    }

    /// 現在用的是 `list` 的哪幾個；自己寫的、對不到的是空的。後端只給連起來的字，照字認：多的先，被包住的不算
    pub fn using(&self, list: &[Sense]) -> HashSet<usize> {
        if self.zh_from == "user" {
            return HashSet::new();
        }
        let cut = |s: &str| -> Vec<String> {
            let v = s.split(['；', '、']).map(|p| p.trim().to_owned());
            v.filter(|p| !p.is_empty()).collect()
        };
        let mut left = cut(&self.zh);
        let all = left.clone();
        let mut v: Vec<(usize, Vec<String>)> =
            (list.iter().map(|s| cut(&s.say())).enumerate()).collect();
        v.sort_by_key(|(i, p)| (std::cmp::Reverse(p.len()), *i));
        let mut out = HashSet::new();
        for (i, p) in v {
            if p.iter().any(|x| left.contains(x)) && p.iter().all(|x| all.contains(x)) {
                left.retain(|x| !p.contains(x));
                out.insert(i);
            }
        }
        // 有一段對不到：不是照這幾個意思存的，不要打一半的勾
        if left.is_empty() {
            out
        } else {
            HashSet::new()
        }
    }

    /// 小卡上改了意思：換了勾，或寫了不一樣的。勾全拿掉不算（總要有一個意思）
    pub fn changed(&self, list: &[Sense], picked: &HashSet<usize>, own: &str) -> bool {
        match own.trim() {
            "" => !picked.is_empty() && *picked != self.using(list),
            own => own != self.own(),
        }
    }

    /// 小卡上：意思列裡看不出現在用哪個時寫的那行
    pub fn now(&self, list: &[Sense]) -> Option<String> {
        (!self.zh.is_empty() && self.using(list).is_empty())
            .then(|| format!("現在的意思：{}", self.zh))
    }
}

impl Lookup {
    pub fn about(&self) -> String {
        about(self.ipa.as_deref(), &self.part_of_speech, &self.cefr_level)
    }
}

/// 小卡存的那顆鈕；None 是沒有東西要存，不放。`mine`：存過的字；`has`：這句存過了；`mean`：改了意思
pub fn save_label(mine: bool, has: bool, mean: bool) -> Option<&'static str> {
    Some(match (mine, has, mean) {
        (false, ..) => "加進單字庫",
        (_, true, true) => "存修改",
        (_, true, false) => return None,
        (_, false, _) => "把這句也加進去",
    })
}

/// 小卡、清單上整張拿掉的那顆
pub const TAKE: &str = "從單字庫拿掉";
/// 存過的字，自己寫意思那格的提示；沒存過的
pub const REWRITE: &str = "改成自己寫的意思";
pub const WRITE: &str = "自己寫意思";

/// 拿掉了：連句子一起，說清楚
pub fn taken(i: &Item) -> String {
    match i.lines.len() {
        0 | 1 => format!("{} 從單字庫拿掉了", i.word),
        n => format!("{} 和它的 {n} 句從單字庫拿掉了", i.word),
    }
}

/// 按了復原。`back`：放回來的是拿掉的那張，不是收回剛存的
pub fn undone(back: bool) -> &'static str {
    match back {
        true => "放回單字庫了，句子和複習進度都在",
        false => "收回了，沒有加進去",
    }
}

/// 存好了說什麼、復原用的編號。`mean`：這次有換意思
pub fn stored(word: &str, s: Stored, mean: bool) -> (String, Option<String>) {
    match s {
        Stored::Added(id) => (format!("{word} 已加進單字庫"), Some(id)),
        Stored::Line(id) => (format!("這句加進 {word} 那張卡了"), Some(id)),
        Stored::Same if mean => (format!("{word} 的意思改好了"), None),
        Stored::Same => (format!("{word} 已經在單字庫了"), None),
    }
}

/// 查不到字典
pub fn miss(e: &ApiError) -> &'static str {
    match e {
        ApiError::Parse(_) => "字典沒有這個字，可以自己寫意思",
        ApiError::Http(404) => "字典還沒開放，先存字，意思可以自己寫",
        _ => "現在查不到字典，先存起來也可以",
    }
}
pub const SLOW: &str = "比平常久，還在查…不用等，可以先存";
pub const SOON: &str = "字典準備中，大約一分鐘，好了會自己出現。也可以先存";
pub const NOT_SOON: &str = "字典還沒準備好，先存起來也可以";
pub const NO_SENSE: &str = "字典沒有，編纂會補；先存下來也可以";

/// 存了字，後端在寫例句、畫圖
pub const WRITING: &str = "例句正在寫，好了會自己出現";
pub const DRAWING: &str = "圖正在畫，好了會自己出現";
/// 圖有了但這次沒拿到
pub const NO_PIC: &str = "圖這次沒拿到";

/// 請 Natasha 講這個字
pub fn ask(word: &str, line: Option<&str>) -> String {
    match line {
        Some(l) => format!("「{word}」在這句是什麼意思、怎麼用：「{}」", l.trim()),
        None => format!("「{word}」是什麼意思、怎麼用？"),
    }
}

/// 帶進一句話裡的字最多幾個：她的回答本來就在對話串裡，不用整段再送一次
const QUOTE_MAX: usize = 300;

/// 選了一段字按「講解」：併成一行、太長的截掉
pub fn explain(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(QUOTE_MAX) {
        Some((i, _)) => format!("講解這段：「{}…」", &line[..i]),
        None => format!("講解這段：「{line}」"),
    }
}

/// 原句挖掉要考的字
pub fn cloze(l: &Line) -> String {
    match l.at() {
        Some(r) => format!("{}{HOLE}{}", &l.text[..r.start], &l.text[r.end..]),
        None => l.text.clone(),
    }
}

/// 手上沒牌，是因為沒拿到（不是做完了）：原因。做完了是 None。`err`：最近一次連網的原因
pub fn no_deck(s: &Session, err: Option<&str>) -> Option<String> {
    let lost = s.card().is_none() && (err.is_some() || !s.dealt());
    lost.then(|| err.unwrap_or("今天的牌還沒拿到").to_owned())
}

/// 手上沒牌的時候。`none`：剛才多要也沒有
pub fn no_cards(done: u32, none: bool) -> String {
    match (none, done) {
        (true, _) => "沒有可以提前複習的了，再去存幾個字".into(),
        (_, 0) => "現在沒有到期的字".into(),
        (_, n) => format!("複習了 {n} 張，到期的字會再排進來"),
    }
}

impl WordCard {
    /// 卡片最上面那行
    pub fn head(&self) -> String {
        let v = [
            self.is_new.then_some("新的字"),
            self.again.then_some("剛剛忘了，再一次"),
            (self.word.is_none() && !self.book_title.is_empty()).then_some(&*self.book_title),
        ];
        v.into_iter().flatten().collect::<Vec<_>>().join(" · ")
    }

    /// 考什麼
    pub fn prompt(&self) -> &'static str {
        match self.ask() {
            Ask::Cloze => "空格是哪個字？先說出來再翻面",
            Ask::Listen => "聽這句，聽到要學的那個字了嗎？",
            Ask::Meaning => "意思是什麼？先說出來再翻面",
        }
    }

    /// 意思下面提醒的：還沒挑過、有好幾個
    pub fn unpicked(&self) -> Option<&'static str> {
        (self.word.as_ref())
            .filter(|i| !i.zh_picked && i.senses.len() > 1)
            .map(|_| "這個字有好幾個意思，按「改意思」挑這句用的那個")
    }

    /// 給 Natasha 看的：還沒翻面不說答案
    pub fn seen(&self, shown: bool) -> String {
        if shown {
            let l = self.backs().into_iter().next().unwrap_or_default().text;
            return format!("複習單字：{} {} {l}", self.heading, self.zh());
        }
        match (self.ask(), self.line()) {
            (Ask::Cloze, Some(l)) => format!("複習單字，挖空還沒作答：{}", cloze(l)),
            (Ask::Listen, _) => "複習單字：聽原句想意思，還沒作答".into(),
            _ => format!("複習單字：{}，還沒翻面", self.heading),
        }
    }
}
/// 忘太多次
pub const STUCK: &str = "這張忘了很多次。換一個意思、自己寫一句提示，或按「不再出」先放下";

impl View {
    /// 給 Natasha 看的：我的單字，或複習中的那張
    pub fn seen(&self) -> Vec<String> {
        let mut out = vec!["單字庫".to_owned()];
        match self.session.as_ref().filter(|s| s.open) {
            Some(s) => out.extend(s.card().map(|c| c.seen(s.shown))),
            None => out.extend(self.items.iter().map(|i| format!("{} {}", i.word, i.zh))),
        }
        out
    }
}

impl Words {
    /// 改意思：自己寫的（`own`）優先，再來是點的那幾個；什麼都沒挑就不動
    pub fn remean(&self, api: &Client, id: i64, picked: &HashSet<usize>, own: &str) {
        let v = self.view();
        let Some(i) = v.item(id) else { return };
        let own = own.trim();
        let wrote = i.zh_from == "user";
        if !own.is_empty() && !(wrote && own == i.zh) {
            return self.write_zh(api, id, own);
        }
        let of: Vec<&Sense> = (i.senses.iter().enumerate())
            .filter(|(k, _)| picked.contains(k))
            .map(|(_, s)| s)
            .collect();
        if of.is_empty() {
            // 自己寫的清空了：回到字典的
            if own.is_empty() && wrote {
                self.write_zh(api, id, "");
            }
            return;
        }
        if of.iter().all(|s| !s.id.is_empty()) {
            return self.pick(api, id, of.iter().map(|s| s.id.clone()).collect());
        }
        // 斷網時從字表來的意思沒有編號：當成自己寫的
        let say = of.iter().map(|s| s.say()).collect::<Vec<_>>().join("；");
        self.write_zh(api, id, &say);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(due: u32, new: u32) -> Today {
        Today {
            due,
            new,
            ..Today::default()
        }
    }

    #[test]
    fn 今天幾張那行_對不起來就不寫到期和新字() {
        assert_eq!(today_line(5, day(3, 2)), "3 張到期、2 個新字，大約 1 分鐘");
        assert_eq!(today_line(12, day(12, 0)), "12 張到期，大約 2 分鐘");
        assert_eq!(today_line(4, day(12, 5)), "大約 1 分鐘");
    }

    #[test]
    fn 今天那張_沒做過的不說做完了_剩的之後排() {
        let mut v = View::default();
        v.today.later = 3;
        let (title, hint, go) = headline(&v);
        assert_eq!((&*title, &*hint), ("今天沒有要複習的", "另外 3 張之後再排"));
        assert!(go.is_none());
        (v.today.left, v.today.due) = (2, 2);
        let (title, hint, go) = headline(&v);
        assert_eq!(title, "今天複習 2 張");
        assert!(hint.ends_with("；另外 3 張之後再排"), "{hint}");
        assert_eq!(go, Some("開始複習"));
    }

    #[test]
    fn 我的單字照字_意思_變化形_句子找() {
        let i = Item {
            word: "thrilled".into(),
            zh: "非常興奮的".into(),
            forms: vec!["thrill".into()],
            lines: vec![Line {
                text: "I was Thrilled to speak.".into(),
                video_id: Some("v1".into()),
                start_ms: Some(900),
                ..Line::default()
            }],
            ..Item::default()
        };
        for q in ["", "thri", "興奮", "to speak"] {
            assert!(hits(&i, q), "{q}");
        }
        assert!(!hits(&i, "token"));
        let at = |v: &str, ms: Option<i64>, text: &str| NewLine {
            kind: "media".into(),
            video_id: Some(v.into()),
            start_ms: ms,
            end_ms: None,
            text: text.into(),
            zh: None,
            surface: String::new(),
            range: None,
        };
        assert!(i.has_line(Some(&at("v1", Some(900), "字幕改過"))) && i.has_line(None));
        assert!(!i.has_line(Some(&at("v2", Some(900), ""))));
        // 她說的沒有時間：同一集也要字一樣才算存過
        let mut hers = i.clone();
        hers.lines[0].start_ms = None;
        assert!(hers.has_line(Some(&at("v1", None, "I was Thrilled to speak."))));
        assert!(!hers.has_line(Some(&at("v1", None, "Another one."))));
    }

    #[test]
    fn 講解選的那段_併成一行_太長截掉() {
        assert_eq!(explain(" 折現率\n 變高 "), "講解這段：「折現率 變高」");
        let long = explain(&"字".repeat(QUOTE_MAX + 5));
        assert_eq!(long, format!("講解這段：「{}…」", "字".repeat(QUOTE_MAX)));
    }

    #[test]
    fn 小卡_打勾的是現在用的_改了才有鈕() {
        let s = |zh: &[&str]| Sense {
            zh: zh.iter().map(|z| (*z).to_owned()).collect(),
            ..Sense::default()
        };
        let list = [s(&["甲", "乙"]), s(&["甲"]), s(&["丙"]), s(&["丁"])];
        let mut i = Item {
            zh: "甲、乙；丙".into(),
            zh_from: "dict".into(),
            ..Item::default()
        };
        // 「甲」被第一個包住，不另外打勾；後端用「、」連的一樣認得
        assert_eq!(i.using(&list), HashSet::from([0, 2]));
        i.zh = "甲、乙、丙".into();
        assert_eq!(i.using(&list), HashSet::from([0, 2]));
        assert_eq!(i.now(&list), None);
        assert!(!i.changed(&list, &HashSet::from([0, 2]), " "));
        assert!(!i.changed(&list, &HashSet::new(), ""), "勾全拿掉不算");
        assert!(i.changed(&list, &HashSet::from([2]), ""));
        assert!(i.changed(&list, &HashSet::from([0, 2]), "我的"));
        // 自己寫的、對不到的：不打勾，寫出來
        i.zh = "甲、不在裡面".into();
        assert!(i.using(&list).is_empty() && i.now(&list).is_some());
        (i.zh, i.zh_from) = ("丙".into(), "user".into());
        assert_eq!(i.now(&list).as_deref(), Some("現在的意思：丙"));
        assert!(!i.changed(&list, &HashSet::new(), "丙"));

        assert_eq!(save_label(true, true, false), None);
        assert_eq!(save_label(true, true, true), Some("存修改"));
        assert_eq!(save_label(true, false, false), Some("把這句也加進去"));
        assert_eq!(save_label(false, false, false), Some("加進單字庫"));
    }

    #[test]
    fn 挖空不洩漏長度_對不上範圍就整句_沒翻面不跟她說答案() {
        let mut l = Line {
            text: "I was thrilled to speak.".into(),
            range: Some((6, 14)),
            ..Line::default()
        };
        assert_eq!(cloze(&l), "I was ______ to speak.");
        let c = WordCard {
            heading: "thrilled".into(),
            ask: "cloze".into(),
            word: Some(Item {
                zh: "興奮的".into(),
                lines: vec![l.clone()],
                ..Item::default()
            }),
            ..WordCard::default()
        };
        assert!(!c.seen(false).contains("thrilled"));
        assert!(c.seen(true).contains("興奮的"));
        l.range = None;
        assert_eq!(cloze(&l), l.text);
    }
}
