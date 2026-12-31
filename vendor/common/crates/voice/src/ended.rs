//! 他講完了沒：安靜一下不一定是講完，可能還在想。照聽到的字分三級，決定再等多久（[`crate::live`]）。
//!
//! 句尾的句號不能信：半句聽寫也會加上去。語調分數（[`ended`] 的 `turn`）只有日文、韓文、英文準，
//! 中文沒有，全看字；沒帶分數也只看字。

/// 聽起來講完了沒
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    /// 是一句完整的話
    Yes,
    /// 看不出來：多等一下
    Unsure,
    /// 停在「然後」「因為」「我想想」這種地方：他還在想，等久一點
    No,
}

/// 停在這些字上就是還沒講完
const OPEN: &[&str] = &[
    "嗯",
    "呃",
    "然後",
    "因為",
    "所以",
    "但是",
    "可是",
    "不過",
    "還有",
    "而且",
    "或是",
    "或者",
    "以及",
    "如果",
    "要是",
    "比如",
    "比如說",
    "例如",
    "譬如",
    "像是",
    "包括",
    "就是",
    "就是說",
    "的話",
    "另外",
    "首先",
    "其實",
    "為了",
    "關於",
    "除了",
    "雖然",
    "只是",
    "有時候",
    "對了",
    "我想",
    "我想問",
    "想問",
    "想要",
    "我覺得",
    "你覺得",
    "我是說",
    "意思是",
    "我想想",
    "想一下",
    "想一想",
    "我看看",
    "我看一下",
    "應該",
    "可能",
    "還是",
    "或",
    "和",
    "跟",
    "與",
    "把",
    "被",
    "讓",
    "給",
    "從",
    "在",
    "就",
    "也",
    "很",
    "太",
    "更",
    "最",
    "是",
    "這種",
    "那種",
    "えっと",
    "ええと",
    "それで",
    "でも",
    "だから",
    "つまり",
    "とか",
    "から",
    "ので",
    "たら",
    "なら",
    "は",
    "が",
    "を",
    "그리고",
    "그래서",
    "근데",
    "그런데",
    "하지만",
    "그러니까",
    "만약",
    "왜냐하면",
    "지만",
    "니까",
    "면서",
    "으면",
    "하면",
    "을",
    "를",
    "에서",
    "한테",
];
/// 剛好以上面的字結尾，其實是別的詞
const WORDS: &[&str] = &[
    "飽和",
    "溫和",
    "總和",
    "共和",
    "現在",
    "存在",
    "實在",
    "成就",
    "變更",
    "參與",
    "不是",
    "也是",
    "都是",
    "有可能",
    "不應該",
    "不可能",
    "こんにちは",
    "こんばんは",
];
/// 整句只有這個：發語詞，後面才是要說的
const ALONE: &[&str] = &[
    "那", "那個", "這個", "我", "你", "欸", "啊", "あの", "その", "그", "어", "음", "저기",
];
/// 整句只有這個：就是回答
const REPLY: &[&str] = &[
    "是",
    "是的",
    "對",
    "對啊",
    "好",
    "好啊",
    "好的",
    "可以",
    "不要",
    "不用",
    "不是",
    "沒有",
    "有",
    "要",
    "會",
    "不會",
    "知道",
    "謝謝",
    "懂",
    "懂了",
    "再來",
    "下一個",
    "yes",
    "no",
    "yeah",
    "ok",
    "okay",
    "right",
    "thanks",
    "thank you",
    "はい",
    "いいえ",
    "うん",
    "네",
    "예",
    "아니요",
    "응",
];
/// 以這些結尾就是問完、說完
const DONE: &[&str] = &[
    "嗎",
    "呢",
    "吧",
    "嘛",
    "喔",
    "哦",
    "囉",
    "謝謝",
    "一下",
    "一次",
    "一遍",
    "給我聽",
    "給我看",
    "什麼意思",
    "怎麼辦",
    "完了",
    "好了",
    "懂了",
    "夠了",
    "知道了",
    "か",
    "ね",
    "よ",
    "です",
    "ます",
    "ました",
    "ません",
    "ください",
    "요",
    "다",
    "까",
    "죠",
    "니",
];
/// 問句常常停在這裡；整句只有這個的，後面可能還有
const ASKS: &[&str] = &[
    "什麼",
    "為什麼",
    "多少",
    "幾個",
    "誰",
    "哪裡",
    "哪個",
    "哪一個",
    "怎麼做",
    "怎麼用",
    "怎麼算",
];
/// 「我想問…」後面有這些才算問到了
const QUESTION: &[&str] = &[
    "什麼",
    "怎麼",
    "嗎",
    "呢",
    "哪",
    "誰",
    "幾",
    "多少",
    "多久",
    "如何",
    "是不是",
    "有沒有",
    "能不能",
    "可不可",
    "會不會",
    "要不要",
    "差在",
    "差別",
    "意思",
    "原因",
];
/// 英文停在這些字上就是還沒講完
const EN: &[&str] = &[
    "and", "but", "because", "so", "if", "or", "um", "uh", "the", "a", "an", "to", "of", "with",
    "like", "for", "in", "on", "at", "from", "by", "about", "between", "than", "which", "when",
    "while", "is", "are", "was", "were", "my", "your", "i", "we", "then", "also", "very",
];

fn cjk(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{4e00}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}')
}

/// `turn`：聽寫順便聽語調給的，0 是還沒講完、1 是講完了；沒有、或不是 0 到 1 的數字就只看字
pub fn ended(text: &str, turn: Option<f32>) -> Ended {
    let turn = turn.filter(|t| (0.0..=1.0).contains(t));
    match words(text) {
        Ended::No => Ended::No,
        // 日韓英完整的句子幾乎不會低到這裡
        _ if turn.is_some_and(|t| t < 0.1) => Ended::No,
        Ended::Unsure if turn.is_some_and(|t| t >= 0.5) => Ended::Yes,
        e => e,
    }
}

fn words(text: &str) -> Ended {
    let t = text.trim();
    let s = t
        .trim_end_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    // 沒有字（咳嗽、雜音）：沒有要等的，早點回去
    if s.is_empty() || common_chat::hold_only(t) || common_chat::go_on_only(t) {
        return Ended::Yes;
    }
    if t.ends_with(['？', '?', '！', '!']) || REPLY.contains(&&*s) {
        return Ended::Yes;
    }
    if ALONE.contains(&&*s) || t.ends_with(['，', '、', '…', ',']) || t.ends_with("...") {
        return Ended::No;
    }
    let ends = |l: &[&str]| l.iter().any(|w| s.ends_with(w));
    if !s.ends_with(cjk) {
        let last = s.rsplit(' ').next().unwrap_or(&s);
        return if EN.contains(&last) {
            Ended::No
        } else {
            Ended::Unsure
        };
    }
    if ends(OPEN) && !ends(WORDS) {
        return Ended::No;
    }
    // 「我想問那個」：說要問，還沒問到
    let any = |l: &[&str]| l.iter().any(|w| s.contains(w));
    if any(&["想問", "請問", "想知道"]) && !any(QUESTION) {
        return Ended::No;
    }
    // 「那個電路的」還沒講完；「是我的」「怎麼做的」講完了
    let whole = |w: &&str| s.contains(*w);
    if s.ends_with('的') {
        return if ["是", "怎麼", "什麼", "誰", "真", "有", "好"]
            .iter()
            .any(whole)
        {
            Ended::Unsure
        } else {
            Ended::No
        };
    }
    if ends(DONE) || ends(ASKS) && s.chars().count() > 4 {
        return Ended::Yes;
    }
    Ended::Unsure
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 看字分三級() {
        for t in [
            "我想問計數器，然後…",
            "我想問計數器然後。",
            "我想問那個",
            "請問這顆電容。",
            "因為。",
            "這個電路的",
            "我想想。",
            "讓我想一下",
            "那個",
            "對了",
            "我覺得",
            "這個跟",
            "嗯…",
            "如果的話，",
            "What is this and",
            "I want to know about",
            "それで",
            "그리고",
            "電容在",
        ] {
            assert_eq!(ended(t, None), Ended::No, "{t}");
        }
        for t in [
            "這是什麼？",
            "然後呢",
            "飽和是什麼意思",
            "可以再講一次",
            "你幫我解釋一下",
            "講完了",
            "好。",
            "對",
            "不是",
            "停",
            "等一下",
            "繼續",
            "What is it like?",
            "Yes.",
            "これは何ですか",
            "뭐예요",
            "",
            "。",
        ] {
            assert_eq!(ended(t, None), Ended::Yes, "{t}");
        }
        for t in [
            "電晶體進入飽和",
            "幫我解釋這個電路",
            "我是說現在",
            "這是怎麼做的",
            "為什麼",
            "What is sand",
            "電容",
        ] {
            assert_eq!(ended(t, None), Ended::Unsure, "{t}");
        }
    }

    #[test]
    fn 語調分數只在三級裡選_怪的當沒有() {
        assert_eq!(ended("What is sand", Some(0.7)), Ended::Yes);
        assert_eq!(ended("What is sand", Some(0.05)), Ended::No);
        assert_eq!(ended("What is sand", Some(0.3)), Ended::Unsure);
        assert_eq!(
            ended("What is this and", Some(0.99)),
            Ended::No,
            "字看得出沒講完就等"
        );
        for odd in [f32::NAN, f32::INFINITY, -1.0, 2.0] {
            assert_eq!(ended("What is sand", Some(odd)), Ended::Unsure, "{odd}");
        }
    }
}
