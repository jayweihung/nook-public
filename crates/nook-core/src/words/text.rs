//! 字幕上點到哪個字、連成片語、在字幕裡找已經存的字。位置在 App 裡用位元組，跟後端講用字元數（code point）。

use std::collections::HashMap;
use std::ops::Range;

/// 一次最多存幾個字、幾個字元（後端同樣的上限）
pub const MAX_WORDS: usize = 6;
pub const MAX_CHARS: usize = 80;
/// 例句最多幾個字元
pub const MAX_LINE: usize = 500;

/// 拉丁字母（含重音）和數字；中文、日文、標點都不是
fn letter(c: char) -> bool {
    c.is_alphanumeric() && c < '\u{250}'
}

fn joins(c: char) -> bool {
    matches!(c, '\'' | '\u{2019}' | '-' | '\u{2010}' | '\u{2011}')
}

/// 一句裡的英文字（位元組範圍）。`don't`、`state-of-the-art` 是一個字；只有數字的不算
pub fn words_in(text: &str) -> Vec<Range<usize>> {
    let c: Vec<(usize, char)> = text.char_indices().collect();
    let end = |i: usize| c.get(i).map_or(text.len(), |x| x.0);
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        if !letter(c[i].1) {
            i += 1;
            continue;
        }
        let from = i;
        while i < c.len()
            && (letter(c[i].1) || (joins(c[i].1) && c.get(i + 1).is_some_and(|n| letter(n.1))))
        {
            i += 1;
        }
        if c[from..i].iter().any(|x| x.1.is_alphabetic()) {
            out.push(c[from].0..end(i));
        }
    }
    out
}

/// 彎引號轉直、不同的連字號轉一般的、空白收成一格
pub fn plain(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| match c {
            '\u{2018}' | '\u{2019}' => '\'',
            '\u{2010}' | '\u{2011}' => '-',
            c => c,
        })
        .collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 比對用：[`plain`] 再轉小寫
pub fn key(s: &str) -> String {
    plain(s).to_lowercase()
}

/// 選了一句裡連著的哪幾個字
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    words: Vec<Range<usize>>,
    from: usize,
    to: usize,
}

impl Pick {
    /// 點到的那個字；點在空白、標點、中文上是 None
    pub fn at(text: &str, byte: usize) -> Option<Pick> {
        let words = words_in(text);
        let i = words.iter().position(|w| w.contains(&byte))?;
        let p = Pick {
            words,
            from: i,
            to: i,
        };
        p.fits(text).then_some(p)
    }

    /// 這句第一個字（鍵盤打開）；整句沒有英文是 None
    pub fn first(text: &str) -> Option<Pick> {
        let words = words_in(text);
        (!words.is_empty()).then_some(Pick {
            words,
            from: 0,
            to: 0,
        })
    }

    /// 拖選的一段：碰到的字整個算進來。沒碰到字、超過上限是 None
    pub fn span(text: &str, sel: Range<usize>) -> Option<Pick> {
        let words = words_in(text);
        let hit = |w: &Range<usize>| w.start < sel.end && w.end > sel.start;
        let from = words.iter().position(hit)?;
        let to = words.iter().rposition(hit)?;
        let p = Pick { words, from, to };
        p.fits(text).then_some(p)
    }

    /// 在這句裡的位元組範圍
    pub fn range(&self) -> Range<usize> {
        self.words[self.from].start..self.words[self.to].end
    }

    /// 畫面上的樣子（彎引號轉直）
    pub fn text(&self, line: &str) -> String {
        plain(&line[self.range()])
    }

    pub fn count(&self) -> usize {
        self.to - self.from + 1
    }

    /// 這句的每個字，和在不在選的裡面（小卡裡點旁邊的字用）
    pub fn words(&self) -> impl Iterator<Item = (Range<usize>, bool)> + '_ {
        let on = self.from..=self.to;
        (self.words.iter().enumerate()).map(move |(i, w)| (w.clone(), on.contains(&i)))
    }

    /// 換成前一個、後一個字（變回一個字）；到頭就不動
    pub fn step(&self, by: i32) -> Pick {
        let edge = if by < 0 { self.from } else { self.to };
        let i = edge
            .saturating_add_signed(by as isize)
            .min(self.words.len() - 1);
        Pick {
            words: self.words.clone(),
            from: i,
            to: i,
        }
    }

    /// Shift＋方向鍵：右邊加長、縮短
    pub fn grow(&self, text: &str, by: i32) -> Pick {
        let to =
            (self.to.saturating_add_signed(by as isize)).clamp(self.from, self.words.len() - 1);
        let p = Pick { to, ..self.clone() };
        if p.fits(text) {
            p
        } else {
            self.clone()
        }
    }

    /// 小卡裡點第 `i` 個字：旁邊的連進來，點選著的頭尾就拿掉，隔著的改成連到那裡；太長就只選那個字
    pub fn tap(&self, text: &str, i: usize) -> Pick {
        let i = i.min(self.words.len() - 1);
        let (mut from, mut to) = (self.from.min(i), self.to.max(i));
        if from == self.from && to == self.to {
            // 點的是選著的：一個字的不動，頭尾的拿掉，中間的只留它
            match (from == to, i == from, i == to) {
                (true, ..) => {}
                (_, true, _) => from += 1,
                (_, _, true) => to -= 1,
                _ => (from, to) = (i, i),
            }
        }
        let words = self.words.clone();
        let p = Pick { words, from, to };
        if p.fits(text) {
            return p;
        }
        Pick {
            from: i,
            to: i,
            ..p
        }
    }

    /// 換成後端給的範圍（字元數，例如句子裡認出的片語）；對不上是 None
    pub fn at_chars(text: &str, range: (usize, usize)) -> Option<Pick> {
        Pick::span(text, bytes(text, range)?)
    }

    fn fits(&self, text: &str) -> bool {
        self.count() <= MAX_WORDS && text[self.range()].chars().count() <= MAX_CHARS
    }
}

/// 位元組範圍 → 字元數
pub fn chars(text: &str, r: &Range<usize>) -> (usize, usize) {
    let n = |b: usize| text.get(..b).map_or(0, |s| s.chars().count());
    (n(r.start), n(r.end))
}

/// 字元數 → 位元組範圍；超出、反過來、空的是 None
pub fn bytes(text: &str, (a, b): (usize, usize)) -> Option<Range<usize>> {
    if a >= b {
        return None;
    }
    let at = |n: usize| {
        (text.char_indices().map(|x| x.0))
            .chain([text.len()])
            .nth(n)
    };
    Some(at(a)?..at(b)?)
}

/// 句子太長時留選的那段附近（最多 [`MAX_LINE`] 字元），回那一段和選的在裡面的字元位置
pub fn clip(text: &str, r: &Range<usize>) -> (String, (usize, usize)) {
    let (a, b) = chars(text, r);
    let len = text.chars().count();
    if len <= MAX_LINE {
        return (text.to_owned(), (a, b));
    }
    let from = b.saturating_sub(MAX_LINE / 2).min(a).min(len - MAX_LINE);
    let s = text.chars().skip(from).take(MAX_LINE).collect();
    (s, (a - from, b - from))
}

/// 已經存的字在一句裡的位置：照後端給的 `forms` 找，長的先、不重疊；片語的字之間只能隔空白
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Known {
    /// 第一個字 → （全部的字, 單字的編號）
    by: HashMap<String, Vec<(Vec<String>, i64)>>,
}

impl Known {
    pub fn new<'a>(items: impl Iterator<Item = (i64, &'a str, &'a [String])>) -> Known {
        let mut by: HashMap<String, Vec<(Vec<String>, i64)>> = HashMap::new();
        for (id, word, forms) in items {
            for f in std::iter::once(word).chain(forms.iter().map(String::as_str)) {
                let k = key(f);
                let parts: Vec<String> = k.split(' ').map(str::to_owned).collect();
                if parts[0].is_empty() {
                    continue;
                }
                let e = by.entry(parts[0].clone()).or_default();
                if !e.iter().any(|x| x.0 == parts) {
                    e.push((parts, id));
                }
            }
        }
        for v in by.values_mut() {
            v.sort_by_key(|x| std::cmp::Reverse(x.0.len()));
        }
        Known { by }
    }

    pub fn is_empty(&self) -> bool {
        self.by.is_empty()
    }

    pub fn hits(&self, text: &str) -> Vec<(Range<usize>, i64)> {
        if self.by.is_empty() {
            return Vec::new();
        }
        let at = words_in(text);
        let low: Vec<String> = at.iter().map(|r| key(&text[r.clone()])).collect();
        let mut out = Vec::new();
        let mut i = 0;
        while i < at.len() {
            let fits = |parts: &Vec<String>| {
                low.get(i..i + parts.len()) == Some(&parts[..])
                    && (at[i..i + parts.len()].windows(2))
                        .all(|w| text[w[0].end..w[1].start].trim().is_empty())
            };
            let hit = self
                .by
                .get(&low[i])
                .and_then(|v| v.iter().find(|(p, _)| fits(p)));
            match hit {
                Some((p, id)) => {
                    out.push((at[i].start..at[i + p.len() - 1].end, *id));
                    i += p.len();
                }
                None => i += 1,
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: &str = "I’m looking forward to the state-of-the-art demo, 看 2 個 café’s.";

    fn at(p: &str) -> Pick {
        Pick::at(S, S.find(p).unwrap()).unwrap()
    }

    #[test]
    fn 斷字_縮寫和連字號算一個字_中文數字標點不算() {
        let w: Vec<&str> = words_in(S).into_iter().map(|r| &S[r]).collect();
        let want = [
            "I’m",
            "looking",
            "forward",
            "to",
            "the",
            "state-of-the-art",
            "demo",
            "café’s",
        ];
        assert_eq!(w, want);
        assert_eq!(at("I’m").text(S), "I'm");
        for miss in [" looking", ", 看", "看", "2"] {
            assert!(Pick::at(S, S.find(miss).unwrap()).is_none(), "{miss}");
        }
        assert!(words_in("").is_empty() && Pick::first("好的。").is_none());
        // 句尾的引號不算在字裡
        assert_eq!(words_in("'dogs' - x"), [1..5, 9..10]);
    }

    #[test]
    fn 連成片語_加長_縮短_點旁邊的字() {
        let p = at("looking").grow(S, 1).grow(S, 1);
        assert_eq!((p.text(S).as_str(), p.count()), ("looking forward to", 3));
        assert_eq!(p.grow(S, -1).text(S), "looking forward");
        assert_eq!(at("looking").grow(S, -1).text(S), "looking");
        assert_eq!(p.step(1).text(S), "the");
        assert_eq!(p.step(-1).text(S), "I'm");
        assert_eq!(at("I’m").step(-1).text(S), "I'm");
        assert_eq!(at("café").step(1).text(S), "café's");
        // 點選外面的連進來、點頭尾拿掉、點中間只留它
        assert_eq!(p.tap(S, 4).text(S), "looking forward to the");
        assert_eq!(p.tap(S, 1).text(S), "forward to");
        assert_eq!(p.tap(S, 3).text(S), "looking forward");
        assert_eq!(p.tap(S, 2).text(S), "forward");
        assert_eq!(at("looking").tap(S, 1).text(S), "looking");
        // 超過 6 個字：加長停住、點太遠只選那個字
        let long = "a b c d e f g h";
        let six = Pick::span(long, 0..11).unwrap();
        assert_eq!((six.count(), six.grow(long, 1).count()), (6, 6));
        assert_eq!(six.tap(long, 7).text(long), "h");
        assert!(Pick::span(long, 0..15).is_none());
        assert!(Pick::at(&"x".repeat(81), 3).is_none());
    }

    #[test]
    fn 拖選的_切到一半的字整個算_沒碰到字是空的() {
        let a = S.find("ooking").unwrap();
        let b = S.find("orward").unwrap() + 1;
        assert_eq!(Pick::span(S, a..b).unwrap().text(S), "looking forward");
        let gap = S.find(" 看").unwrap();
        assert!(Pick::span(S, gap..gap + 4).is_none());
    }

    #[test]
    fn 字元和位元組互換_超出的不收() {
        let r = at("looking").range();
        assert_eq!(chars(S, &r), (4, 11));
        assert_eq!(bytes(S, (4, 11)), Some(r));
        let n = S.chars().count();
        assert_eq!(bytes(S, (0, n)), Some(0..S.len()));
        for bad in [(4, 4), (5, 4), (0, n + 1)] {
            assert_eq!(bytes(S, bad), None);
        }
        assert_eq!(
            Pick::at_chars(S, (4, 22)).unwrap().text(S),
            "looking forward to"
        );
    }

    #[test]
    fn 太長的句子留選的那段附近() {
        let t = format!("{}WORD{}", "好".repeat(700), "x".repeat(400));
        let at = t.find("WORD").unwrap();
        let (s, (a, b)) = clip(&t, &(at..at + 4));
        assert_eq!(s.chars().count(), MAX_LINE);
        assert_eq!(&s[bytes(&s, (a, b)).unwrap()], "WORD");
        assert_eq!(clip("a b", &(2..3)), ("a b".into(), (2, 3)));
    }

    #[test]
    fn 字幕裡找存過的_長的先_只隔空白() {
        let forms = |s: &str| s.split('|').map(str::to_owned).collect::<Vec<_>>();
        let (a, b) = (
            forms("look|looks|looking"),
            forms("look forward to|looking forward to"),
        );
        let k = Known::new([(1, "look", &a[..]), (2, "look forward to", &b[..])].into_iter());
        let hit = |t: &str| -> Vec<(String, i64)> {
            (k.hits(t).into_iter())
                .map(|(r, i)| (t[r].to_owned(), i))
                .collect()
        };
        assert_eq!(
            hit("Looking  forward to it. He looks, forward to overlook."),
            [("Looking  forward to".into(), 2), ("looks".into(), 1)]
        );
        assert!(Known::default().hits("look").is_empty());
    }
}
