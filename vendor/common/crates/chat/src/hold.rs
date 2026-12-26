//! 只是叫她等一下的那句：人對談時說「等一下」，對方停下來安靜等，不會回一段話。
//!
//! 整句只有「等一下」「先停」「wait」「ちょっと待って」「잠깐만」這類（可以重複、帶語助詞和標點）才算；
//! 後面還接著問事情的（「等一下，這個 q 是什麼」）照常送。她在講時開口她就會自己停，不用先說這句。

/// 只說了「等一下」這類：畫面停下她（不念了、不寫了），這句不送、她不回
pub fn hold_only(said: &str) -> bool {
    only(said, HOLD)
}

/// 「等一下」停著的時候，這句是不是只叫她接著講（「繼續」「go on」）；沒停著的不要問這個，那句可能是在問她
pub fn go_on_only(said: &str) -> bool {
    only(said, GO_ON)
}

/// 去掉前後的語助詞，整句都是 `words` 裡的
fn only(said: &str, words: &[&str]) -> bool {
    let mut s: String = said
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    if s.is_empty() {
        return false;
    }
    // 前後的語助詞、稱呼
    loop {
        let before = s.len();
        for w in LEAD {
            if let Some(r) = s.strip_prefix(w) {
                s = r.to_owned();
            }
        }
        for w in TAIL {
            if let Some(r) = s.strip_suffix(w) {
                s = r.to_owned();
            }
        }
        if s.len() == before {
            break;
        }
    }
    if s.is_empty() {
        return false;
    }
    // 一句裡可以重複好幾次：「等一下，等一下」「wait wait」
    while !s.is_empty() {
        let Some(w) = words
            .iter()
            .filter(|w| s.starts_with(*w))
            .max_by_key(|w| w.len())
        else {
            return false;
        };
        s.drain(..w.len());
        while let Some(t) = TAIL.iter().find(|t| s.starts_with(*t)) {
            s.drain(..t.len());
        }
    }
    true
}

/// 去掉標點和空白、轉小寫之後比
const HOLD: &[&str] = &[
    // 中文
    "等一下",
    "等一等",
    "等等",
    "等下",
    "稍等",
    "稍等一下",
    "先等一下",
    "你等一下",
    "妳等一下",
    "停一下",
    "先停",
    "先停一下",
    "暫停",
    "停停",
    "停",
    "慢著",
    "且慢",
    "先別說",
    "先不要說",
    "你先停",
    "妳先停",
    // 英文
    "wait",
    "waitaminute",
    "waitasecond",
    "waitasec",
    "holdon",
    "holdup",
    "hangon",
    "justasec",
    "justasecond",
    "hangonasec",
    "hangonasecond",
    "holdonasec",
    "holdonasecond",
    "waitamoment",
    "justamoment",
    "onesec",
    "onesecond",
    "pause",
    "stop",
    "hold",
    // 日文
    "ちょっと待って",
    "ちょっとまって",
    "ちょっと待ってください",
    "待って",
    "まって",
    "待ってください",
    "ちょっと",
    "ストップ",
    "止まって",
    // 韓文
    "잠깐만",
    "잠깐만요",
    "잠깐",
    "잠시만",
    "잠시만요",
    "기다려",
    "기다려요",
    "기다려줘",
    "멈춰",
];

/// 接著講
const GO_ON: &[&str] = &[
    // 中文
    "繼續",
    "繼續講",
    "繼續說",
    "繼續念",
    "繼續上課",
    "可以繼續",
    "可以繼續了",
    "接著講",
    "接著說",
    "接著念",
    "往下講",
    "往下說",
    // 英文
    "goon",
    "goahead",
    "continue",
    "keepgoing",
    "carryon",
    "resume",
    // 日文
    "続けて",
    "続けてください",
    "続きを",
    "つづけて",
    // 韓文
    "계속",
    "계속해",
    "계속해요",
    "계속해줘",
    "계속하세요",
];

/// 前面可以有的
const LEAD: &[&str] = &[
    "natasha",
    "娜塔莎",
    "老師",
    "請",
    "你",
    "妳",
    "please",
    "那個",
    "欸",
    "誒",
    "喂",
    "嗯",
    "呃",
    "哎",
    "啊",
    "好",
    "okay",
    "ok",
    "oh",
    "um",
    "uh",
    "hey",
    "あの",
    "えっと",
    "ねえ",
    "あ",
    "저기",
    "어",
    "아",
];

/// 後面可以有的
const TAIL: &[&str] = &[
    "natasha",
    "娜塔莎",
    "老師",
    "喔",
    "哦",
    "啦",
    "嘛",
    "吧",
    "呢",
    "啊",
    "呀",
    "唷",
    "好嗎",
    "好不好",
    "please",
    "pls",
    "plz",
    "ね",
    "よ",
    "요",
];

#[cfg(test)]
mod tests {
    use super::{go_on_only, hold_only};

    #[test]
    fn 只叫她接著講的都算_有別的話就不算() {
        for s in [
            "繼續",
            "好，繼續吧",
            "你繼續講。",
            "老師請繼續",
            "可以繼續了",
            "Okay, go on.",
            "please continue",
            "続けてください",
            "계속해줘",
        ] {
            assert!(go_on_only(s), "{s}");
        }
        for s in [
            "",
            "好",
            "等一下",
            "繼續講上次那個例子",
            "為什麼要繼續",
            "go on with the second example",
        ] {
            assert!(!go_on_only(s), "{s}");
        }
    }

    #[test]
    fn 只叫她等的都算() {
        for s in [
            "等一下",
            "等一下，等一下。",
            "等一下等一下",
            "欸等等",
            "等等啦",
            "先停一下好嗎？",
            "Natasha，等一下",
            "停",
            "Wait.",
            "wait, wait",
            "Hold on!",
            "hang on a sec",
            "Just a second please",
            "ちょっと待って",
            "ちょっと待ってください。",
            "あ、待って待って",
            "잠깐만요",
            "잠깐만, 잠깐만",
            "  等一下  ",
        ] {
            assert!(hold_only(s), "{s}");
        }
    }

    #[test]
    fn 後面還有話_或根本不是叫她等的照常送() {
        for s in [
            "",
            "。",
            "等一下，這個 q 是什麼",
            "等一下要考什麼",
            "wait, what is a flip-flop",
            "stop condition 是什麼",
            "停車場",
            "我等一下再看",
            "ちょっと聞きたいんだけど",
            "잠깐 이거 뭐야",
            "好",
            "嗯",
            "ok",
        ] {
            assert!(!hold_only(s), "{s}");
        }
    }
}
