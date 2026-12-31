//! 中文的粗體。Markdown 規定收尾的 `**` 前面是標點、後面緊接著字就不算收尾（開頭反過來也一樣），
//! 英文會空一格沒事，中文「**……。**接著」整段都露出星號。畫之前先換成認得出來的寫法。

use std::ops::Range;

/// 看不見的字。`&` 是標點，隔開星號和後面的字。拿內文當字用（念稿、標題、給她看）的由 [`crate::math::each_alt`] 拿掉
pub(crate) const GAP: &str = "&#8203;";

/// 標點是中文的移到星號外面（字和總長都不變）；記號（`` ` ``、連結的 `)`）移不得，中間隔一個看不見的字。
/// 程式碼、數學圖裡的不動；兩邊都是英數的（`2**(n-1)`）不是這個問題，也不動
pub fn bold(md: &str) -> String {
    bold_said(md, 0..0).0
}

/// 同 [`bold`]，`said`（正在念的那句在 `md` 的哪裡）跟著移
pub fn bold_said(md: &str, mut said: Range<usize>) -> (String, Range<usize>) {
    if !md.contains("**") {
        return (md.into(), said);
    }
    let mut out = String::with_capacity(md.len() + 16);
    // 開頭那兩顆星在 `out` 的哪裡
    let mut open: Option<usize> = None;
    let mut at = 0;
    let mut gap = |out: &mut String, i: usize| {
        out.insert_str(i, GAP);
        if said.is_empty() {
            return;
        }
        // 從這裡開始的那句往後讓，到這裡為止的那句不動
        said.start += if said.start >= i { GAP.len() } else { 0 };
        said.end += if said.end > i { GAP.len() } else { 0 };
    };
    while let Some(c) = md[at..].chars().next() {
        let rest = &md[at..];
        let run = |c: char| rest.len() - rest.trim_start_matches(c).len();
        let n = match c {
            '\\' => 1 + rest[1..].chars().next().map_or(0, char::len_utf8),
            '`' => {
                let n = run('`');
                code_end(&rest[n..], n).map_or(n, |z| n + z)
            }
            '*' => run('*'),
            '\n' => {
                if rest[1..].trim_start_matches([' ', '\t']).starts_with('\n') {
                    open = None;
                }
                1
            }
            c => c.len_utf8(),
        };
        at += n;
        if c != '*' || n != 2 {
            out.push_str(&rest[..n]);
            continue;
        }
        let after = md[at..].chars().next();
        let Some(o) = open else {
            open = after
                .is_some_and(|c| !c.is_whitespace())
                .then_some(out.len());
            out.push_str("**");
            continue;
        };
        let inner = &out[o + 2..];
        let (Some(first), Some(last)) = (inner.chars().next(), inner.chars().next_back()) else {
            out.push_str("**");
            continue;
        };
        if last.is_whitespace() {
            out.push_str("**");
            continue;
        }
        let one = first.len_utf8() == inner.len();
        let before = out[..o].chars().next_back();
        open = None;
        if stuck(last, after) {
            if last.is_ascii() || one {
                out.push_str("**");
                let end = out.len();
                gap(&mut out, end);
            } else {
                out.truncate(out.len() - last.len_utf8());
                out.push_str("**");
                out.push(last);
            }
        } else {
            out.push_str("**");
        }
        if stuck(first, before) {
            if first.is_ascii() || one {
                gap(&mut out, o);
            } else {
                out.replace_range(o..o + 2 + first.len_utf8(), &format!("{first}**"));
            }
        }
    }
    (out, said)
}

/// 粗體邊上的 `edge` 是標點，外面緊接著字：認不出來
fn stuck(edge: char, out: Option<char>) -> bool {
    !edge.is_alphanumeric()
        && out.is_some_and(|c| c.is_alphanumeric() && !(c.is_ascii() && edge.is_ascii()))
}

/// 一段程式碼收在哪（含收尾那串 `` ` ``）；同一段裡沒收尾是 None
fn code_end(s: &str, n: usize) -> Option<usize> {
    let mut at = 0;
    loop {
        let i = at + s[at..].find('`')?;
        if s[..i].contains("\n\n") {
            return None;
        }
        let m = s[i..].len() - s[i..].trim_start_matches('`').len();
        if m == n {
            return Some(i + m);
        }
        at = i + m;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use markdown::{mdast::Node, to_mdast, ParseOptions};

    /// 畫出來的字，粗體包在〔〕裡
    fn seen(md: &str) -> String {
        fn walk(n: &Node, out: &mut String) {
            match n {
                Node::Text(t) => out.push_str(&t.value),
                Node::InlineCode(t) => out.push_str(&t.value),
                Node::Strong(s) => {
                    out.push('〔');
                    s.children.iter().for_each(|n| walk(n, out));
                    out.push('〕');
                }
                n => (n.children().into_iter().flatten()).for_each(|n| walk(n, out)),
            }
        }
        let mut out = String::new();
        walk(&to_mdast(md, &ParseOptions::gfm()).unwrap(), &mut out);
        out.replace('\u{200b}', "")
    }

    // mutation：拿掉任一邊的 stuck → 對應那幾行露出星號
    #[test]
    fn chinese_bold_shows_no_stars() {
        for (md, want) in [
            ("**走幾毫米。**差別在距離", "〔走幾毫米〕。差別在距離"),
            (
                "是**符號大小（sign）**與**補數**",
                "是〔符號大小（sign〕）與〔補數〕",
            ),
            ("說**「積木」**而且", "說「〔積木〕」而且"),
            ("**`reg`**這個名字", "〔reg〕這個名字"),
            ("看**[這裡](https://a.b)**再說", "看〔這裡〕再說"),
            ("這是**`reg`**", "這是〔reg〕"),
            ("**一**、**二**", "〔一〕、〔二〕"),
            ("**重點。** 接著", "〔重點。〕 接著"),
            ("**好！**\n\n下一段**對。**嗯", "〔好！〕下一段〔對〕。嗯"),
        ] {
            assert_eq!(seen(&bold(md)), want, "{md}");
        }
        assert!(
            seen("**走幾毫米。**差別").contains("**"),
            "套件自己認得了：這支可以拿掉"
        );
    }

    #[test]
    fn leaves_the_rest_alone() {
        for md in [
            "沒有粗體",
            "`**甲。**乙`",
            "-2**(n-1), 2**(n-1)",
            "**沒收尾。\n\n甲**乙",
            "\\**甲。\\**乙",
            "***甲。***乙",
            "** 甲。** 乙",
            "****",
        ] {
            assert_eq!(bold(md), md);
        }
    }

    // mutation：gap 不移 said → 念到的那句標歪
    #[test]
    fn the_line_being_read_moves_along() {
        let md = "**`reg`**這個名字。第二句。";
        let a = md.find("第二句").unwrap();
        let (got, said) = bold_said(md, a..md.len());
        assert_eq!(&got[said], "第二句。");
        let md = "**好。**第二句。";
        let a = md.find("第二句").unwrap();
        let (got, said) = bold_said(md, a..md.len());
        assert_eq!(&got[said], "第二句。");
    }
}
