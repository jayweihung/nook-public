//! Natasha 回答裡點回原處的連結（#778；寫法定在她的角色檔，跟 `wiki:` 連結一起用）：
//! `book:<書 id>#p=<頁>`、`book:<書 id>#cfi=<epubcfi(…)>`、`media:<影片 id>@<毫秒>`、`chip:<設計>/<檔>#L<行>`。
//! 這裡只拆字，開哪一頁由桌面和手機自己接。字是模型寫的：格式不對的一律不認，點了不動。

use crate::audio::percent_decode;
use crate::reader::{location_at, At};

#[derive(Debug, Clone, PartialEq)]
pub enum Spot {
    /// Wiki 頁：`wiki:<slug>`，或老師回答裡寫的網頁網址 `/engine/wiki?path=<slug>`
    Wiki(String),
    /// `at` 沒有就開在上次讀到的地方
    Book { id: u64, at: Option<At> },
    /// `ms` 沒有就從上次聽到的地方
    Media { id: String, ms: Option<i64> },
    /// `file` 是設計裡的路徑；行從 1 起
    Chip {
        design: String,
        file: String,
        line: Option<usize>,
    },
}

const WEB_WIKI: &str = "/engine/wiki?path=";

/// 連結 → App 裡的哪裡；不是這幾種、格式不對是 None。老師的回答只開這裡認得的，模型寫的網址不帶人出去（同網頁）
pub fn parse(url: &str) -> Option<Spot> {
    let url = percent_decode(url)?;
    if let Some(slug) = crate::wiki::link_slug(&url).or_else(|| url.strip_prefix(WEB_WIKI)) {
        return (!slug.is_empty()).then(|| Spot::Wiki(slug.into()));
    }
    if let Some(rest) = url.strip_prefix("book:") {
        let (id, at) = cut(rest, '#');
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
            .map(|id| Spot::Book { id, at });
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
    let (path, line) = cut(url.strip_prefix("chip:")?, '#');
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
    let line = match line {
        None => None,
        Some(l) => {
            let n = l.strip_prefix('L').filter(|n| digits(n))?;
            Some(n.parse().ok().filter(|&n| n >= 1)?)
        }
    };
    Some(Spot::Chip {
        design: design.into(),
        file: file.into(),
        line,
    })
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
        let book = |id, at| Some(Spot::Book { id, at });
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
                line: Some(12)
            })
        );
        assert_eq!(
            parse("chip:%E8%A8%88%E6%95%B8%E5%99%A8/a.v"),
            Some(Spot::Chip {
                design: "計數器".into(),
                file: "a.v".into(),
                line: None
            })
        );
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
            "book:1#q=2",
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
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
