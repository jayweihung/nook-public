//! Natasha 回答裡點回原處的連結（#778；寫法定在她的角色檔，跟 `wiki:` 連結一起用）：
//! `book:<書 id>#p=<頁>`（PDF 可再接 `&q=<原句>`：從那頁找起，找不到停在那頁）、`book:<書 id>#cfi=<epubcfi(…)>`、`book:<書 id>#q=<原句>`、`media:<影片 id>@<毫秒>`、`chip:<設計>/<檔>#L<行>`，
//! 波形是 `chip:<設計>/<檔>#t=<時間>&s=<訊號>`（兩樣可以只寫一樣）。
//! 這裡只拆字，開哪一頁由桌面和手機自己接。字是模型寫的：格式不對的一律不認，點了不動。

use crate::audio::percent_decode;
use crate::reader::{location_at, At};
use crate::wave::Point;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq)]
pub enum Spot {
    /// Wiki 頁：`wiki:<slug>`，或老師回答裡寫的網頁網址 `/engine/wiki?path=<slug>`
    Wiki(String),
    /// `at` 沒有就開在上次讀到的地方；`quote` 是書裡的一句原文，開書後由閱讀器找
    Book {
        id: u64,
        at: Option<At>,
        quote: Option<String>,
    },
    /// `ms` 沒有就從上次聽到的地方
    Media { id: String, ms: Option<i64> },
    /// `file` 是設計裡的路徑
    Chip {
        design: String,
        file: String,
        at: Option<InChip>,
    },
}

/// 晶片的檔裡哪裡
#[derive(Debug, Clone, PartialEq)]
pub enum InChip {
    /// 原始碼第幾行，從 1 起
    Line(usize),
    Wave(Point),
}

const WEB_WIKI: &str = "/engine/wiki?path=";

/// 連結 → App 裡的哪裡；不是這幾種、格式不對是 None。外面的網址開不開看 [`opens`]
pub fn parse(url: &str) -> Option<Spot> {
    let url = percent_decode(url)?;
    if let Some(slug) = crate::wiki::link_slug(&url).or_else(|| url.strip_prefix(WEB_WIKI)) {
        return (!slug.is_empty()).then(|| Spot::Wiki(slug.into()));
    }
    if let Some(rest) = url.strip_prefix("book:") {
        let (id, at) = cut(rest, '#');
        let (at, quote) = match at {
            Some(a) if a.starts_with("q=") => (None, Some(&a[2..])),
            Some(a) if a.starts_with("p=") => match a.split_once("&q=") {
                Some((p, q)) => (Some(p), Some(q)),
                None => (at, None),
            },
            _ => (at, None),
        };
        let quote = quote.map(str::trim).filter(|q| !q.is_empty());
        if quote.is_none() && at.is_none() && rest.contains('#') {
            return None; // `#q=` 後面沒字；有頁碼的照樣翻到那頁
        }
        let at = match at {
            None => None,
            Some(a) => {
                let loc = match a.strip_prefix("cfi=") {
                    Some(c) => c.starts_with("epubcfi(").then_some(c)?,
                    None => a.strip_prefix("p=").filter(|p| digits(p))?,
                };
                Some(location_at(loc)?.1)
            }
        };
        return digits(id)
            .then(|| id.parse().ok())
            .flatten()
            .map(|id| Spot::Book {
                id,
                at,
                quote: quote.map(Into::into),
            });
    }
    if let Some(rest) = url.strip_prefix("media:") {
        let (id, ms) = cut(rest, '@');
        let ok = !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b));
        let ms = match ms {
            None => None,
            Some(m) => Some(digits(m).then(|| m.parse().ok()).flatten()?),
        };
        return ok.then(|| Spot::Media { id: id.into(), ms });
    }
    let (path, at) = cut(url.strip_prefix("chip:")?, '#');
    let (design, file) = path.split_once('/')?;
    let bad = |s: &str| {
        s.is_empty()
            || s.chars().any(char::is_control)
            || s.split(['/', '\\'])
                .any(|p| p.is_empty() || p == "." || p == "..")
    };
    if bad(design) || bad(file) {
        return None;
    }
    let at = match at {
        None => None,
        Some(l) => Some(match l.strip_prefix('L') {
            Some(n) => InChip::Line(n.parse().ok().filter(|&x| digits(n) && x >= 1)?),
            None => InChip::Wave(Point::parse(l)?),
        }),
    };
    Some(Spot::Chip {
        design: design.into(),
        file: file.into(),
        at,
    })
}

/// 設計名、檔名、訊號名放進連結：會弄斷 markdown 連結和 [`parse`] 的字編碼，中文照留（同後端的 `_href`）
pub(crate) fn href(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_whitespace() || "()<>%#&".contains(c) {
            out.push_str(&format!("%{:02X}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// 回答的出處（後端只放那一輪工具真的讀過、回答裡也寫到的 https）；標題畫面用不到不收
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Source {
    pub url: String,
}

/// 回答裡的這個連結做不做成可點的：外面的網址要在 `sources` 裡（整串一樣）而且是 https，不然畫成一般字；
/// App 裡的（`wiki:`、`book:` 這些）照舊
pub fn opens(url: &str, sources: &[Source]) -> bool {
    let is = |p: &str| {
        url.get(..p.len())
            .is_some_and(|u| u.eq_ignore_ascii_case(p))
    };
    if is("https://") {
        return sources.iter().any(|s| s.url == url);
    }
    !is("http://")
}

fn cut(s: &str, at: char) -> (&str, Option<&str>) {
    s.split_once(at).map_or((s, None), |(a, b)| (a, Some(b)))
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 四種連結() {
        let book = |id, at| {
            Some(Spot::Book {
                id,
                at,
                quote: None,
            })
        };
        assert_eq!(parse("book:12#p=34"), book(12, Some(At::Page(34))));
        assert_eq!(parse("book:12"), book(12, None));
        let cfi = "epubcfi(/6/4[id/9]!/4/2[x],/3:7,/3:9)";
        assert_eq!(
            parse(&format!("book:7#cfi={cfi}")),
            book(7, Some(At::Cfi(cfi.into())))
        );
        // 有的 markdown 會把網址編碼過再交出來
        assert_eq!(
            parse("book:7#cfi=epubcfi(/6/4%5Bid%5D!/4)"),
            book(7, Some(At::Cfi("epubcfi(/6/4[id]!/4)".into())))
        );
        assert_eq!(
            parse("media:dQw4w9WgXcQ@61500"),
            Some(Spot::Media {
                id: "dQw4w9WgXcQ".into(),
                ms: Some(61500)
            })
        );
        assert_eq!(
            parse("chip:counter/rtl/counter.v#L12"),
            Some(Spot::Chip {
                design: "counter".into(),
                file: "rtl/counter.v".into(),
                at: Some(InChip::Line(12))
            })
        );
        assert_eq!(
            parse("chip:%E8%A8%88%E6%95%B8%E5%99%A8/a.v"),
            Some(Spot::Chip {
                design: "計數器".into(),
                file: "a.v".into(),
                at: None
            })
        );
        let wave = |t: Option<&str>, s: Option<&str>| {
            Some(Spot::Chip {
                design: "counter".into(),
                file: "wave.vcd".into(),
                at: Some(InChip::Wave(Point {
                    time: t.map(Into::into),
                    sig: s.map(Into::into),
                })),
            })
        };
        let own = format!("chip:counter/wave.vcd#t=1.25%20µs&s={}", href("tb.q (3) &"));
        assert_eq!(parse(&own), wave(Some("1.25 µs"), Some("tb.q (3) &")));
        assert_eq!(parse("chip:counter/wave.vcd#t=40"), wave(Some("40"), None));
        assert_eq!(
            parse("chip:counter/wave.vcd#s=cnt[3:0]"),
            wave(None, Some("cnt[3:0]"))
        );
    }

    // mutation：q= 當成不認得的位置 → 點書的原句沒反應
    #[test]
    fn 書裡的原句() {
        let q = |s: &str| {
            Some(Spot::Book {
                id: 12,
                at: None,
                quote: Some(s.into()),
            })
        };
        assert_eq!(
            parse("book:12#q=%E5%8E%9F%E5%8F%A5%20100%25%20%23%E4%B8%80"),
            q("原句 100% #一")
        );
        assert_eq!(parse("book:12#q=  a = b "), q("a = b"));
        assert_eq!(parse("book:12#q=%20"), None);
        assert_eq!(parse("book:x#q=a"), None);
        // mutation：&q= 併進頁碼 → 整個連結點了沒反應
        assert_eq!(
            parse("book:12#p=260&q=P%20%26q=%20x"),
            Some(Spot::Book {
                id: 12,
                at: Some(At::Page(260)),
                quote: Some("P &q= x".into()),
            })
        );
        assert_eq!(parse("book:12#p=0&q=a"), None);
        // mutation：空的 q 整個不認 → 她附的「第幾頁」點了沒反應
        assert_eq!(parse("book:12#p=260&q="), parse("book:12#p=260"));
        assert!(parse("book:12#p=260&q=").is_some());
    }

    // mutation：拿掉網頁網址那半 → 老師回答裡的 Wiki 連結點了沒反應
    #[test]
    fn wiki_頁() {
        let wiki = |s: &str| Some(Spot::Wiki(s.into()));
        assert_eq!(parse("wiki:科技/數位電路"), wiki("科技/數位電路"));
        assert_eq!(
            parse("/engine/wiki?path=%E7%A7%91%E6%8A%80%2Fa"),
            wiki("科技/a")
        );
        assert_eq!(parse("/engine/wiki?path="), None);
    }

    // mutation：不看清單 → 模型寫的網址點得出去
    #[test]
    fn 外面的網址只開出處裡有的() {
        let s: Vec<Source> = serde_json::from_str(
            r#"[{"title":"甲","url":"https://a.com/x?p=1&q=2"},{"title":"乙","url":"http://b.com"}]"#,
        )
        .unwrap();
        assert!(opens("https://a.com/x?p=1&q=2", &s));
        for bad in [
            "https://a.com/x",
            "https://a.com/x?p=1&q=2#y",
            "HTTPS://evil.com",
            "http://b.com",
        ] {
            assert!(!opens(bad, &s), "{bad}");
        }
        assert!(!opens("https://a.com/x?p=1&q=2", &[]), "沒有出處：都不開");
        for own in ["wiki:科技/a", "book:12#p=3", "/engine/wiki?path=a"] {
            assert!(opens(own, &[]), "{own}");
        }
    }

    #[test]
    fn 格式不對的不認() {
        for bad in [
            "",
            "wiki:",
            "/engine/wiki?slug=a",
            "https://a.com",
            "book:",
            "book:x#p=1",
            "book:+1",
            "book:1#p=0",
            "book:1#p=abc",
            "book:1#cfi=/6/4",
            "book:1#x=2",
            "book:1#cfi=12",
            "media:",
            "media:a b@1",
            "media:a@-5",
            "media:a@",
            "media:a/../b@1",
            "chip:counter",
            "chip:/a.v",
            "chip:c/../../etc/passwd",
            "chip:c/a.v#12",
            "chip:c/a.v#L0",
            "chip:c/a.v#L+1",
            "chip:c/a.vcd#t=",
            "chip:c/a.vcd#t=-5ns",
            "chip:c/a.vcd#t=5 分",
            "chip:c/a.vcd#t=1.2.3ns",
            "chip:c/a.vcd#t=5ns&s=",
            "chip:c/a.vcd#s= ",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
