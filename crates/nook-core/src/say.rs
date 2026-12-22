//! 用這台電腦自己的聲音念（#921）：哪些字要念、用哪個聲音。真的發出聲音的在 nook-desktop 的 local_say.rs。

use crate::math::each_alt;
use crate::natasha::{dest, speakable, Dest};

/// 一次最多念幾個字
pub const MAX: usize = 4000;
const MORE: &str = "後面太長，先念到這裡。";

/// 回答（[`crate::wiki::prepare`] 之後的 markdown）變成要念的字：不念程式碼、表格、圖和連結的網址，算式只說「算式」，直接寫的網址只說「連結」。
/// 沒有字可以念就是空的
pub fn script(md: &str) -> String {
    let md = each_alt(md, |_| "算式".into());
    let mut out = String::new();
    let mut code: Option<(char, usize)> = None;
    for line in md.lines() {
        let l = line.trim_start().trim_start_matches(['>', ' ']);
        match (code, fence(l)) {
            // 開頭那行後面可以寫語言，但不能再有 `（一行寫完的 ```x``` 不是區塊）
            (None, Some((c, n, rest))) if c != '`' || !rest.contains('`') => code = Some((c, n)),
            (Some((a, m)), Some((b, n, rest))) if a == b && n >= m && rest.trim().is_empty() => {
                code = None
            }
            (None, _) if !l.starts_with('|') => {
                let s = no_urls(&speakable(&no_images(l)));
                // 只有符號的一行（分隔線）不念
                if s.chars().any(char::is_alphanumeric) {
                    out.push_str(&s);
                    out.push('\n');
                }
            }
            _ => {}
        }
    }
    if let Some((i, _)) = out.char_indices().nth(MAX) {
        out.truncate(i);
        out.push('\n');
        out.push_str(MORE);
    }
    out
}

/// 一行是不是程式碼區塊的開頭或結尾：符號、幾個、後面的字
fn fence(l: &str) -> Option<(char, usize, &str)> {
    let c = l.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let rest = l.trim_start_matches(c);
    let n = l.len() - rest.len();
    (n >= 3).then_some((c, n, rest))
}

fn no_urls(l: &str) -> String {
    let mut out = String::with_capacity(l.len());
    let mut rest = l;
    while let Some(i) = ["https://", "http://"]
        .iter()
        .filter_map(|h| rest.find(h))
        .min()
    {
        out.push_str(&rest[..i]);
        out.push_str("連結");
        let url = &rest[i..];
        let end = url.find(|c: char| !c.is_ascii_graphic() || c == ')');
        rest = &url[end.unwrap_or(url.len())..];
    }
    out.push_str(rest);
    out
}

fn no_images(l: &str) -> String {
    let mut out = String::with_capacity(l.len());
    let mut rest = l;
    while let Some(i) = rest.find("![") {
        out.push_str(&rest[..i]);
        let img = &rest[i..];
        rest = match img.find("](").map(|j| (j + 1, dest(&img[j + 1..]))) {
            Some((j, Dest::End(n))) => &img[j + n..],
            _ => &img[2..],
        };
    }
    out.push_str(rest);
    out
}

/// macOS 的聲音（identifier、語言）挑哪一個：只用 Apple 內建的，先台灣中文再大陸中文。
/// Siri、使用者自己錄的個人聲音、別人裝的都不用；沒有就 None，不退回系統預設
pub fn pick<'a>(list: impl Iterator<Item = (&'a str, &'a str)>) -> Option<usize> {
    list.enumerate()
        .filter_map(|(i, (id, lang))| {
            let lang = ["zh-TW", "zh-CN"].iter().position(|l| *l == lang)?;
            let kind = KINDS.iter().position(|k| id.starts_with(k))?;
            Some((lang, kind, i))
        })
        .min()
        .map(|(_, _, i)| i)
}

/// 好聽的在前；舊的 macOS 用後面三種名字。`com.apple.ttsbundle.` 底下還有 Siri 的（`siri_`、`gryphon-`），所以寫到人名
const KINDS: [&str; 7] = [
    "com.apple.voice.premium.",
    "com.apple.voice.enhanced.",
    "com.apple.voice.compact.",
    "com.apple.voice.super-compact.",
    "com.apple.ttsbundle.Mei-Jia-",
    "com.apple.ttsbundle.Ting-Ting-",
    "com.apple.speech.synthesis.voice.",
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn 只念看得懂的字() {
        let md = "## 結論\n\n**可以**，看 [[nand2|反及閘]] 和 [說明](https://a.b/c_(d))。\n\n\
            - 檔案 `nand2_tb.v`\n\n```v\nmodule x;\n```\n\n| 腳 | 值 |\n|---|---|\n| a | 1 |\n\n---\n\n\
            所以 $\\frac{a}{b}$ 會變大。\n\n```mermaid\nflowchart LR\n A --> B\n```\n\n> 引用一句\n";
        let targets = HashMap::from([("nand2".to_owned(), Some("a b/nand2".to_owned()))]);
        let (md, ..) = crate::wiki::prepare(md, &targets, &HashMap::new());
        assert_eq!(
            script(&md),
            "結論\n可以，看 反及閘 和 說明。\n檔案 nand2_tb.v\n所以 算式 會變大。\n引用一句\n"
        );
        // 念的字裡沒有 [[ ]]：有的系統當成控制語音的指令
        let s = script("[[volm 0.1]] 念 [[rate 500]]\n[[");
        assert!(!s.contains('[') && !s.contains(']'), "{s}");
        assert_eq!(script("```\nx\n```\n"), "");
        assert_eq!(script("```一行```\n後面\n"), "一行\n後面\n");
        assert_eq!(script("````\n```\nx\n```\ny\n````\n後面\n"), "後面\n");
        assert_eq!(
            script("看 https://a.b/c_d?e=1，還有（http://x.y）"),
            "看 連結，還有（連結）\n"
        );
    }

    #[test]
    fn 太長就念到上限() {
        let s = script(&"字".repeat(MAX + 5));
        assert_eq!(s.matches('字').count(), MAX);
        assert!(s.ends_with(MORE));
        assert!(!script(&"字".repeat(MAX - 1)).contains(MORE));
    }

    #[test]
    fn 只挑內建的中文聲音() {
        let all = [
            ("com.apple.voice.compact.en-US.Samantha", "en-US"),
            ("com.vendor.cloud.zh-TW.X", "zh-TW"),
            ("com.apple.ttsbundle.siri_Li-mu_zh-TW_compact", "zh-TW"),
            (
                "com.apple.ttsbundle.gryphon-neural_Shufen_zh-TW_premium",
                "zh-TW",
            ),
            ("com.apple.speech.personalvoice.1", "zh-TW"),
            ("com.apple.voice.premium.zh-CN.Lilian", "zh-CN"),
            ("com.apple.voice.compact.zh-HK.Sinji", "zh-HK"),
            ("com.apple.voice.compact.zh-TW.Meijia", "zh-TW"),
            ("com.apple.voice.enhanced.zh-TW.Meijia", "zh-TW"),
        ];
        assert_eq!(pick(all.into_iter()), Some(8));
        assert_eq!(pick(all[..7].iter().copied()), Some(5));
        assert_eq!(pick(all[..5].iter().copied()), None);
        // macOS 27 剛裝好的樣子
        let new = [
            all[3],
            ("com.apple.voice.super-compact.zh-TW.Meijia", "zh-TW"),
        ];
        assert_eq!(pick(new.into_iter()), Some(1));
    }
}
