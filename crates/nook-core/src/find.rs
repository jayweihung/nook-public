//! ⌘K 快速跳到的比對（電腦版、Android 共用）：打幾個字找書、Wiki 頁、影音、頁面和指令
//!
//! 照 Obsidian 快速切換、VS Code ⌘P 的做法：空白分開的每一段都要對到（不分大小寫），
//! 連著對到的比跳著對到的前面，開頭對到的再前面，短的名字比長的前面。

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

#[cfg(test)]
mod tests {
    use super::*;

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
