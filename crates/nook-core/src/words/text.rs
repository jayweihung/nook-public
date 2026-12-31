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

/// 一段字裡點到的字，和它在的那句
#[derive(Debug, Clone, PartialEq)]
pub struct Spot {
    /// 那句英文；點到夾在中文裡的一個字、一個片語時就是那幾個字
    pub text: String,
    pub pick: Pick,
    /// 緊接著寫的中文；沒寫、看不出是翻譯的是 None
    pub zh: Option<String>,
    /// 是完整的一句（可以當例句）
    pub whole: bool,
    /// 點到的字在原本那段字的哪裡（位元組）
    pub at: Range<usize>,
}

/// 英文句子裡會有的字：拉丁字母、數字、半形標點、彎引號、破折號
fn english(c: char) -> bool {
    c != '\n' && (c < '\u{250}' || ('\u{2010}'..='\u{2026}').contains(&c))
}

fn han(c: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&c)
}

/// 句點不是句尾的那幾個縮寫
const SHORT: [&str; 12] = [
    "mr", "mrs", "ms", "dr", "st", "vs", "no", "prof", "e.g", "i.e", "u.s", "u.k",
];

/// 每句的句尾在哪（標點、收尾引號之後，後面有空白的才算）
fn ends(s: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if !matches!(c, '.' | '?' | '!' | '\u{2026}') {
            continue;
        }
        let word = s[..i].rsplit(char::is_whitespace).next().unwrap_or("");
        let word = word.trim_start_matches(|c: char| !c.is_alphanumeric());
        while it
            .next_if(|x| {
                matches!(
                    x.1,
                    '.' | '?' | '!' | '"' | '\'' | ')' | '\u{201d}' | '\u{2019}'
                )
            })
            .is_some()
        {}
        let next = it.peek().map(|x| x.1);
        let title = c == '.' && SHORT.iter().any(|x| word.eq_ignore_ascii_case(x));
        if next.is_none_or(char::is_whitespace) && !(title && next.is_some()) {
            out.push(it.peek().map_or(s.len(), |x| x.0));
        }
    }
    out
}

/// 句子前後不屬於它的：項目符號、「1.」「1:」、外面那層引號。回剩下的在哪
fn trimmed(s: &str) -> Range<usize> {
    let quote = |c: char| {
        matches!(
            c,
            '"' | '\'' | '\u{201c}' | '\u{201d}' | '\u{2018}' | '\u{2019}'
        )
    };
    let mut t = s.trim_start_matches(|c: char| c.is_whitespace() || "-*•–—:;,.)/|=>→".contains(c));
    let n = t.trim_start_matches(|c: char| c.is_ascii_digit());
    if n.len() < t.len() && n.starts_with(['.', ':', ')']) {
        t = n[1..].trim_start();
    }
    let from = s.len() - t.len();
    let mut t = t.trim_end_matches(|c: char| c.is_whitespace() || "-*–—:;,(/|=<".contains(c));
    let inner = t.trim_start_matches(quote);
    let open = t.len() - inner.len();
    if open > 0 {
        t = inner.trim_end_matches(quote);
    } else if t.chars().filter(|c| matches!(c, '"' | '\u{201d}')).count() == 1 {
        t = t.trim_end_matches(quote);
    }
    from + open..from + open + t.len()
}

/// 英文那句後面緊接著的翻譯：括號裡的、或接著寫的第一句中文；裡面有英文的是在解釋，不算
fn meaning(rest: &str) -> Option<String> {
    let skip = |c: char| c.is_whitespace() || "\"'”’」—–-:：→•*".contains(c);
    let s = rest.trim_start_matches(skip);
    let inner = (s.strip_prefix('（').and_then(|s| s.split('）').next()))
        .or_else(|| s.strip_prefix('(').and_then(|s| s.split(')').next()));
    let z = match inner {
        Some(z) => z.trim(),
        None => {
            let end = s
                .char_indices()
                .find(|x| matches!(x.1, '。' | '！' | '？' | '\n'));
            let end = end.map_or(s.len(), |(i, c)| {
                i + if c == '\n' { 0 } else { c.len_utf8() }
            });
            s[..end].trim()
        }
    };
    let says = ["這句", "這裡", "意思是", "也就是"];
    let ok = z.starts_with(|c: char| han(c) || matches!(c, '「' | '『'))
        && z.chars().filter(|c| han(*c)).count() >= 2
        && !z.chars().any(|c| c.is_ascii_alphabetic())
        && !says.iter().any(|x| z.starts_with(x));
    ok.then(|| z.to_owned())
}

/// 她的回答、單字的說明這種中英夾雜的字，點在第 `at` 個位元組：哪個字、在哪一句。點在中文、空白上是 None
pub fn spot(text: &str, at: usize) -> Option<Spot> {
    let from = text.get(..at)?.rfind('\n').map_or(0, |i| i + 1);
    let to = text[at..].find('\n').map_or(text.len(), |i| at + i);
    let line = &text[from..to];
    let at = at - from;
    if !line[at..].starts_with(english) {
        return None;
    }
    // 前後到中文為止
    let a = (line[..at].char_indices().rev())
        .find(|x| !english(x.1))
        .map_or(0, |(i, c)| i + c.len_utf8());
    let b = line[at..]
        .find(|c| !english(c))
        .map_or(line.len(), |i| at + i);
    let run = &line[a..b];
    let cuts = ends(run);
    let at = at - a;
    let start = cuts.iter().rev().find(|e| **e <= at).copied().unwrap_or(0);
    let end = cuts.iter().find(|e| **e > at).copied().unwrap_or(run.len());
    let cut = trimmed(&run[start..end]);
    let cut = start + cut.start..start + cut.end;
    let said = run.get(cut.clone())?;
    let pick = Pick::at(said, at.checked_sub(cut.start)?)?;
    let n = pick.words.len();
    let stop = said.ends_with(['.', '?', '!', '\u{2026}']);
    let upper = said
        .chars()
        .find(|c| c.is_alphabetic())
        .is_some_and(char::is_uppercase);
    let whole = n >= 3 && (stop || (upper && n >= 4)) && said.chars().count() <= MAX_LINE;
    let base = from + a + cut.start;
    let r = pick.range();
    Some(Spot {
        zh: whole.then(|| meaning(&text[from + a + end..])).flatten(),
        text: said.to_owned(),
        whole,
        at: base + r.start..base + r.end,
        pick,
    })
}

/// 拖選了 `sel` 那一段：同一句裡、碰到的字不太多才有；跨句、夾著中文是 None
pub fn spot_span(text: &str, sel: Range<usize>) -> Option<Spot> {
    let first = words_in(text.get(sel.clone())?).first()?.start + sel.start;
    let mut s = spot(text, first)?;
    let base = s.at.start - s.pick.range().start;
    let to = sel.start + text[sel.clone()].trim_end().len();
    let from = sel.start + (sel.len() - text[sel].trim_start().len());
    // 前面多選到引號、項目符號沒關係；多選到別的字就不算
    let lead = &text[from.min(base)..base];
    if !(lead.chars().all(english) && words_in(lead).is_empty()) || to > base + s.text.len() + 2 {
        return None;
    }
    s.pick = Pick::span(
        &s.text,
        from.saturating_sub(base)..(to - base).min(s.text.len()),
    )?;
    let r = s.pick.range();
    s.at = base + r.start..base + r.end;
    Some(s)
}

/// 原文（markdown）的第 `at` 個位元組在連結、網址裡：點了是開連結，不是查字
pub fn in_link(md: &str, at: usize) -> bool {
    let Some(head) = md.get(..at) else {
        return false;
    };
    let from = head.rfind(char::is_whitespace).map_or(0, |i| i + 1);
    let word = md[from..].split_whitespace().next().unwrap_or("");
    if word.contains("://") || word.contains("www.") {
        return true;
    }
    let line = head.rfind('\n').map_or(0, |i| i + 1);
    let open = head[line..].rfind(['[', ']', ')']).map(|i| line + i);
    open.is_some_and(|i| md[i..].starts_with('['))
        && md[at..]
            .find(['[', ']', '\n'])
            .is_some_and(|i| md[at + i..].starts_with("]("))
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

    /// 這集字幕裡有哪些存過的字：（單字的編號，在哪幾句），照第一次出現的順序；廣告句不算
    pub fn lines(&self, cues: &[crate::media::Cue]) -> Vec<(i64, Vec<usize>)> {
        let mut out: Vec<(i64, Vec<usize>)> = Vec::new();
        for (i, c) in cues.iter().enumerate().filter(|(_, c)| !c.is_ad) {
            for (_, id) in self.hits(&c.text) {
                match out.iter_mut().find(|x| x.0 == id) {
                    Some((_, at)) if at.last() == Some(&i) => {}
                    Some((_, at)) => at.push(i),
                    None => out.push((id, vec![i])),
                }
            }
        }
        out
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

/// 再按一次就到下一次出現的那句，最後一次之後回到第一次；`at` 是 [`Known::lines`] 給的，不會是空的
pub fn next_line(at: &[usize], cur: Option<usize>) -> usize {
    (at.iter().copied().find(|&i| cur.is_none_or(|c| i > c))).unwrap_or(at[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 這集有哪些存過的字_一句只算一次_廣告不算_按了到下一次出現() {
        let forms = ["coped".to_owned()];
        let known = Known::new([(7, "cope", &forms[..]), (9, "look back", &[][..])].into_iter());
        let cue = |t: &str, ad| crate::media::Cue::from((0, 1000, t.to_owned(), ad));
        let cues = [
            cue("Look back at it.", false),
            cue("She coped, and I cope.", false),
            cue("Cope with our sponsor.", true),
            cue("Nothing here.", false),
            cue("How do you cope?", false),
        ];
        assert_eq!(known.lines(&cues), [(9, vec![0]), (7, vec![1, 4])]);
        assert!(Known::default().lines(&cues).is_empty());
        let at = [1, 4];
        let go = |cur| next_line(&at, cur);
        assert_eq!(
            [go(None), go(Some(0)), go(Some(1)), go(Some(4))],
            [1, 1, 4, 1]
        );
    }

    const S: &str = "I’m looking forward to the state-of-the-art demo, 看 2 個 café’s.";

    fn at(p: &str) -> Pick {
        Pick::at(S, S.find(p).unwrap()).unwrap()
    }

    /// 點 `word` 第一次出現的地方：（那句, 中文, 成句）
    fn tap(body: &str, word: &str) -> Option<(String, Option<String>, bool)> {
        let s = spot(body, body.find(word)?)?;
        assert_eq!(&body[s.at.clone()], s.pick.text(&s.text), "{body}");
        Some((s.text, s.zh, s.whole))
    }

    #[test]
    fn 她的回答_拖一段在同一句裡才算_連結裡的字不算() {
        let s =
            "用法：Throw someone a lifeline, please. 丟一條救生索。He was thrown a lifeline again.";
        let of = |t: &str| {
            let i = s.find(t).unwrap();
            spot_span(s, i..i + t.len())
        };
        let p = of("a lifeline").unwrap();
        assert_eq!(p.pick.text(&p.text), "a lifeline");
        assert_eq!(&s[p.at.clone()], "a lifeline");
        assert_eq!(p.zh.as_deref(), Some("丟一條救生索。"));
        // 選到半個字算整個字，前後的空白不管
        let p = of("hrown a life").unwrap();
        assert_eq!(p.pick.text(&p.text), "thrown a lifeline");
        assert_eq!(p.text, "He was thrown a lifeline again.");
        for no in ["please. 丟一條", "丟一條救生索", "用法：Throw"] {
            assert_eq!(of(no), None, "{no}");
        }
        let two = "One little step here. Another big step there.";
        assert_eq!(spot_span(two, 11..29), None);

        let md = "see [the lifeline page](https://a.b/c) and lifeline [1] https://x.y/lifeline";
        let at = |n: usize| md.match_indices("lifeline").nth(n).unwrap().0;
        assert!(in_link(md, at(0)) && !in_link(md, at(1)) && in_link(md, at(2)));
    }

    #[test]
    fn 她的回答_點到哪個字就是哪一句_中文跟著() {
        let a = "再來幾句，都是我自己造的例子。\nFor many old people, the radio is a lifeline to the outside world. 對很多老人來說，收音機是他們跟外面世界的連結。a lifeline to 後面接「連到哪裡」。\n回到節目那句，football became a lifeline for them，足球是他們撐下去的依靠。";
        let (s, zh, ok) = tap(a, "radio").unwrap();
        assert_eq!(
            s,
            "For many old people, the radio is a lifeline to the outside world."
        );
        assert_eq!(
            zh.as_deref(),
            Some("對很多老人來說，收音機是他們跟外面世界的連結。")
        );
        assert!(ok);
        // 夾在中文裡的片語不當例句
        assert_eq!(
            tap(a, "football"),
            Some(("football became a lifeline for them".into(), None, false))
        );
        for miss in ["再來", " the radio", "。a"] {
            assert_eq!(tap(a, miss), None, "{miss}");
        }
        assert_eq!(spot(a, a.len()), None);
        assert_eq!(spot("", 0), None);
    }

    #[test]
    fn 她的回答_連著兩句_引號編號縮寫_中文在下一行或括號() {
        let a = "1. \"Mr. Smith lives in the U.S. now.\" He likes it! 他喜歡。\n- It costs 3.5 dollars.\n  （要三塊半。）\nIt’s late. This means 很晚。\nI see it. 這句很常用。";
        assert_eq!(
            tap(a, "Smith").unwrap(),
            ("Mr. Smith lives in the U.S. now.".into(), None, true)
        );
        assert_eq!(
            tap(a, "likes").unwrap(),
            ("He likes it!".into(), Some("他喜歡。".into()), true)
        );
        assert_eq!(
            tap(a, "dollars").unwrap(),
            (
                "It costs 3.5 dollars.".into(),
                Some("要三塊半。".into()),
                true
            )
        );
        // 後面是在解釋、還有英文的，不拿來當翻譯
        assert_eq!(tap(a, "late").unwrap().1, None);
        assert_eq!(tap(a, "see").unwrap(), ("I see it.".into(), None, true));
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

    #[test]
    fn 選句尾的片語也是一個片語() {
        let s = "Then we stack a few of these blocks on top of each other.";
        let i = s.find("each other").unwrap();
        let hit = spot_span(s, i..i + "each other".len()).unwrap();
        assert_eq!(hit.pick.text(&hit.text), "each other");
    }
}
