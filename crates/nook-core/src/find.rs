//! ⌘K 快速跳到的比對（電腦版、Android 共用）：打幾個字找書、Wiki 頁、影音、頁面和指令
//!
//! 照 Obsidian 快速切換、VS Code ⌘P 的做法：空白分開的每一段都要對到（不分大小寫），
//! 連著對到的比跳著對到的前面，開頭對到的再前面，短的名字比長的前面。

use std::ops::Range;

/// 這段字對不對得到 `text`；對得到回分數（越大越前面）
pub fn score(query: &str, text: &str) -> Option<u32> {
    let hay: Vec<char> = text.to_lowercase().chars().collect();
    let mut total = 0u32;
    let mut any = false;
    for word in query.split_whitespace() {
        let w: Vec<char> = word.to_lowercase().chars().collect();
        total += part(&w, &hay)?;
        any = true;
    }
    if !any {
        return None;
    }
    // 一樣對得到，短的（比較接近打的字）前面；最多加 199，蓋不過差一級（4×50）
    Some(total * 4 + (199 - hay.len().min(199)) as u32)
}

/// 一段：連著出現 100（在開頭或字邊再加 50）；只能跳著對到 10；對不到 None
fn part(w: &[char], hay: &[char]) -> Option<u32> {
    if w.is_empty() {
        return Some(0);
    }
    if let Some(at) = hay.windows(w.len()).position(|s| s == w) {
        let edge = at == 0 || !hay[at - 1].is_alphanumeric();
        return Some(if edge { 150 } else { 100 });
    }
    let mut it = hay.iter();
    w.iter().all(|c| it.any(|h| h == c)).then_some(10)
}

/// 照分數排好、同分照原本順序，最多 `limit` 個；`text` 給每項要比的字（標題加作者這類）
pub fn rank<T>(query: &str, items: Vec<T>, text: impl Fn(&T) -> String, limit: usize) -> Vec<T> {
    let mut hit: Vec<(u32, usize, T)> = items
        .into_iter()
        .enumerate()
        .filter_map(|(i, x)| score(query, &text(&x)).map(|s| (s, i, x)))
        .collect();
    hit.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    hit.into_iter().take(limit).map(|(_, _, x)| x).collect()
}

/// 頁裡找字最多標幾處
pub const SPOTS: usize = 2000;

/// 一頁裡找字（⌘F）：`q` 在 `text` 的每一處（byte 範圍，不重疊）。不分大小寫、全半形；中文旁邊有沒有空白都算
/// （「用Verilog」找得到「用 Verilog」），英文字之間的空白照算（the 不會找到 four「th e」dition）；換行不跨過去
pub fn spots(text: &str, q: &str) -> Vec<Range<usize>> {
    let (want, flat) = (flat(q.trim()), flat(text));
    if want.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut at = 0;
    while at + want.len() <= flat.len() && out.len() < SPOTS {
        if want.iter().zip(&flat[at..]).all(|(w, f)| w.0 == f.0) {
            out.push(flat[at].1..flat[at + want.len() - 1].2);
            at += want.len();
        } else {
            at += 1;
        }
    }
    out
}

/// 比對用的字（小寫、半形），每個來自原文哪一段。一串空白留一格，只有兩邊都是英數才留
fn flat(text: &str) -> Vec<(char, usize, usize)> {
    let latin = |c: char| c.is_alphanumeric() && c < '\u{2e80}';
    let mut out: Vec<(char, usize, usize)> = Vec::with_capacity(text.len() / 2);
    let mut gap = None;
    for (i, c) in text.char_indices() {
        let to = i + c.len_utf8();
        let c = match c {
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
            c => c,
        };
        if matches!(c, '\0' | '\u{200b}' | '\u{feff}') {
            continue;
        }
        if c.is_whitespace() && c != '\n' {
            gap = gap.or(Some(i));
            continue;
        }
        if let Some(g) = gap.take().filter(|_| latin(c)) {
            if out.last().is_some_and(|l| latin(l.0)) {
                out.push((' ', g, i));
            }
        }
        out.extend(c.to_lowercase().map(|l| (l, i, to)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found<'a>(text: &'a str, q: &str) -> Vec<&'a str> {
        spots(text, q).into_iter().map(|r| &text[r]).collect()
    }

    #[test]
    fn 頁裡找字_不分大小寫全半形空白() {
        assert_eq!(
            found("用 Verilog 寫，用VERILOG跑", "用verilog"),
            ["用 Verilog", "用VERILOG"]
        );
        assert_eq!(found("ＡＢＣ 和 abc", "aBc"), ["ＡＢＣ", "abc"]);
        assert_eq!(found("aaaa", "aa"), ["aa", "aa"]);
        assert_eq!(found("İstanbul", "stan"), ["stan"]);
        assert_eq!(
            found("the Fourth Edition 在 the end", "THE"),
            ["the", "the"]
        );
        assert_eq!(
            found("Fourth  Edition", "fourth edition"),
            ["Fourth  Edition"]
        );
        assert_eq!(found("在這 一頁", "這一"), ["這 一"]);
        assert!(found("有字", "").is_empty());
        assert!(found("有字", " 　").is_empty());
    }

    #[test]
    fn 頁裡找字_不跨行_有上限() {
        assert!(found("上一段電\n路下一段", "電路").is_empty());
        assert_eq!(spots(&"字".repeat(SPOTS + 5), "字").len(), SPOTS);
    }

    #[test]
    fn 每段都要對到_不分大小寫() {
        assert!(score("rust", "The Rust Book").is_some());
        assert!(score("RUST book", "the rust book").is_some());
        assert!(score("rust go", "The Rust Book").is_none());
        assert!(score("", "任何").is_none());
        assert!(score("   ", "任何").is_none());
    }

    #[test]
    fn 中文跳著打也對得到() {
        assert!(score("晶設", "晶片設計").is_some());
        assert!(score("設晶", "晶片設計").is_none());
    }

    #[test]
    fn 連著的比跳著的前_開頭的再前_短的前() {
        let list = vec!["深度學習入門", "學習深度", "深入的學習度量", "深度"];
        let got = rank("深度", list, |s| s.to_string(), 10);
        // 「深度」最短又在開頭；「深度學習入門」開頭；「學習深度」中間連著；「深入的學習度量」跳著
        assert_eq!(got, ["深度", "深度學習入門", "學習深度", "深入的學習度量"]);
    }

    #[test]
    fn 字邊算開頭_同分照原順序_有上限() {
        assert!(score("wave", "chip/wave view").unwrap() > score("wave", "microwaves").unwrap());
        let got = rank("a", vec!["xa", "ya", "za"], |s| s.to_string(), 2);
        assert_eq!(got, ["xa", "ya"]);
    }
}
