//! 等回答、邊寫邊出字（#1192）：Natasha、老師舉手，電腦、手機同一套。後端一段一段給，這裡把它攤成平滑長出來的字，
//! 還沒有字的時候寫她在做什麼、過了幾秒。計時和畫在各平台：每 [`TICK_MS`] 叫一次 [`step`]，畫 [`tidy`] 過的前段

use markdown::{mdast::Node, to_mdast, ParseOptions};

/// 多久長一次字
pub const TICK_MS: u64 = 50;
/// 問進度時請後端最多等幾秒，有新字就馬上回（不認得這個參數的後端照樣馬上回）
pub const HOLD_SECS: u64 = 8;
/// 後端不會等的時候多久問一次
pub const POLL_MS: u64 = 1000;
/// 有新字：幾乎馬上接著問
const SOON_MS: u64 = 60;
/// 每秒至少幾個字
const PACE: u64 = 40;
/// 落後的字大約用這段時間追上：她常常不到一秒就寫完，整段一起到也要看得出一個字一個字出來
const CATCH_MS: u64 = 1200;
/// 畫面卡住一下（電腦忙、換頁）之後最多補這麼久的字：照過了多久算，卡 1 秒會整段一次跳出來
const STALL_MS: u64 = 3 * TICK_MS;

/// 問完一次，多久再問。`asked`：帶去問的 rev；`got`：回的（後端不會等的沒有）；`took_ms`：這次等了多久
pub fn ask_again(asked: Option<&str>, got: Option<&str>, took_ms: u64) -> u64 {
    match got {
        None => POLL_MS,
        // 說好等卻馬上回一樣的（等的人太多）：退回隔一秒
        Some(_) if asked == got && took_ms < POLL_MS => POLL_MS,
        Some(_) => SOON_MS,
    }
}

/// 帶去問的參數
pub fn hold(rev: Option<&str>) -> Vec<(&'static str, String)> {
    rev.map_or_else(Vec::new, |r| {
        vec![("rev", r.to_string()), ("wait", HOLD_SECS.to_string())]
    })
}

/// 照 [`hold`] 去問，後端最多等幾秒才回
pub fn held(rev: Option<&str>) -> u64 {
    rev.map_or(0, |_| HOLD_SECS)
}

/// 過了 `ms`：已經顯示到第 `shown` 個 byte，接下來顯示到哪。落後越多長得越快
pub fn step(text: &str, shown: usize, ms: u64) -> usize {
    let at = floor(text, shown);
    let ms = ms.min(STALL_MS);
    let left = text[at..].chars().count() as u64;
    let n = (ms * PACE / 1000)
        .max((left * ms).div_ceil(CATCH_MS))
        .max(1);
    text[at..]
        .char_indices()
        .nth(n as usize)
        .map_or(text.len(), |(i, _)| at + i)
}

/// 寫完換成存好的那則，畫面從哪個 byte 接著長：`body` 是畫面上那則（她連著回的會接成一則），`reply` 是她最後那則，
/// `partial` 寫到一半時已經顯示到 `shown`。一整段一起到的從 `reply` 開頭長；`reply` 不在 `body` 裡就整則顯示
pub fn resume(body: &str, reply: &str, partial: &str, shown: usize) -> usize {
    let Some(from) = body.rfind(reply).filter(|_| !reply.is_empty()) else {
        return body.len();
    };
    let done = partial[..floor(partial, shown)].trim();
    from + reply.find(done).map_or(0, |i| i + done.len())
}

fn floor(text: &str, mut i: usize) -> usize {
    i = i.min(text.len());
    while !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

// 圖說、連結標題裡的括號不一定成對。出字和尾行整理要以同一套解析位置為準。
fn formatted(text: &str) -> Option<Node> {
    if text.contains("![") || text.contains("](") {
        to_mdast(text, &ParseOptions::gfm()).ok()
    } else {
        None
    }
}

fn token_at(n: &Node, at: usize) -> Option<&Node> {
    let range = n.position()?;
    if !(range.start.offset..range.end.offset).contains(&at) {
        return None;
    }
    match n {
        Node::Code(_) | Node::ThematicBreak(_) | Node::Image(_) | Node::Link(_) => Some(n),
        _ => n.children()?.iter().find_map(|c| token_at(c, at)),
    }
}

/// 寫到一半的 markdown 前段：最後一行沒寫完的連結先不出現、沒關的粗體和反引號補上，不露記號。
/// 只動尾巴，前面的位置不變
pub fn tidy(full: &str, shown: usize) -> String {
    let text = &full[..floor(full, shown)];
    let start = text.rfind('\n').map_or(0, |i| i + 1);
    let (head, line) = text.split_at(start);
    let open = head.lines().fold(None, |open, l| line_context(open, l).2);
    if line_context(open, line).1 {
        return text.to_owned();
    }
    let tree = formatted(full);
    let token = |at| tree.as_ref().and_then(|n| token_at(n, at));
    if matches!(
        text.len().checked_sub(1).and_then(token),
        Some(Node::Code(_) | Node::ThematicBreak(_))
    ) {
        return text.to_owned();
    }
    // 還看不出是什麼的一行：清單記號、標題、圍欄只寫了記號
    if line.trim().chars().all(|c| "`#*-_>|~".contains(c)) {
        return head.to_owned();
    }
    let (mut code, mut bold, mut end) = (false, false, line.len());
    let mut i = 0;
    while let Some(c) = line[i..].chars().next() {
        let rest = &line[i..];
        if !code && matches!(c, '!' | '[') {
            if let Some(n @ (Node::Image(_) | Node::Link(_))) = token(start + i) {
                let to = n.position().unwrap().end.offset;
                if to > text.len() {
                    end = i;
                    break;
                }
                i = to - start;
                continue;
            }
        }
        match c {
            '`' => code = !code,
            '*' if !code && rest.starts_with("**") => {
                bold = !bold;
                i += 1;
            }
            // 用整行辨認連結，畫到網址結尾前先藏起來。
            '[' if !code => match link(&full[start + i..]) {
                Some(n) if n <= rest.len() => i += n - 1,
                _ => {
                    end = i;
                    break;
                }
            },
            _ => {}
        }
        i += c.len_utf8();
    }
    let mut line = line[..end].to_owned();
    // 粗體開頭或結尾的兩顆星只來了一顆
    if !code && line.ends_with('*') && !line.ends_with("**") {
        line.pop();
    }
    for (open, mark) in [(code, "`"), (bold, "**")] {
        if open {
            // 記號後面還沒有字：連記號一起先不出現
            match line.strip_suffix(mark) {
                Some(l) => line.truncate(l.len()),
                None => line.push_str(mark),
            }
        }
    }
    format!("{head}{line}")
}

// 圍欄內只移除開頭那一行的引用層數，保留程式碼自己的 >。
fn unquote(mut line: &str, limit: usize) -> (&str, usize) {
    let mut depth = 0;
    while depth < limit {
        let Some(body) = line.trim_start().strip_prefix('>') else {
            break;
        };
        line = body;
        depth += 1;
    }
    (line, depth)
}

type Fence<'a> = (&'a str, usize);

/// 這行的內文、是否在圍欄內、下一行沿用的圍欄。引用先結束時當行已是一般文字。
fn line_context<'a>(open: Option<Fence<'a>>, line: &'a str) -> (&'a str, bool, Option<Fence<'a>>) {
    let (body, depth) = unquote(line, open.map_or(usize::MAX, |(_, d)| d));
    let s = body.trim_start();
    if let Some((mark, quotes)) = open.filter(|(_, quotes)| depth == *quotes) {
        let close = s.starts_with(mark) && s.trim_end().chars().all(|c| mark.starts_with(c));
        return (body, true, (!close).then_some((mark, quotes)));
    }
    let next = s
        .chars()
        .next()
        .filter(|c| matches!(c, '`' | '~'))
        .and_then(|c| {
            let n = s.len() - s.trim_start_matches(c).len();
            (n >= 3).then_some((&s[..n], depth))
        });
    (body, false, next)
}

/// 第一個看得到的字。排版記號不算字，連結等整個收到才顯示。
pub fn first_visible(text: &str) -> usize {
    if let Some(start) = formatted_start(text) {
        return start;
    }
    first_in_source(text)
}

fn first_in_source(text: &str) -> usize {
    let mut open = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let base = offset;
        offset += line.len();
        let (mut body, code, next) = line_context(open, line);
        open = next;
        if code != open.is_some() {
            continue;
        }
        while let Some((at, c)) = body
            .char_indices()
            .find(|(_, c)| !c.is_whitespace() && (code || !"`#*-_>|~".contains(*c)))
        {
            let start = base + line.len() - body.len() + at;
            let end = start + c.len_utf8();
            // 圖片只排出圖說。和連結一起判斷，不能先把 ! 當成已出字。
            if !code
                && body[at..].starts_with("![")
                && tidy(text, end + 1).get(end..end + 1) != Some("[")
            {
                body = &body[at + 1..];
                continue;
            }
            if code || c != '[' || tidy(text, end).get(start..end) == Some("[") {
                return end;
            }
            let Some(n) = link(&text[start..]) else {
                return 0;
            };
            // 空標籤不會畫出字，跳過網址再找下一個可見字。
            if n > 1 && body[at + 1..].trim_start().starts_with(']') {
                body = &body[at + n..];
                continue;
            }
            return start + n;
        }
    }
    0
}

/// 圖片只顯示圖說。按 GFM 原文位置找首字，避免把包住空圖說的連結當成文字，
/// 或把縮排程式碼、無效網址裡的圖片字樣當成空圖說。
pub(crate) fn formatted_start(text: &str) -> Option<usize> {
    fn first(n: &Node, text: &str) -> Option<usize> {
        let p = n.position()?;
        let start = p.start.offset;
        let end = p.end.offset;
        let raw = &text[start..end];
        match n {
            Node::Image(i) => (!i.alt.trim().is_empty()).then_some(end),
            Node::Link(l) => l.children.iter().find_map(|c| first(c, text)).map(|_| end),
            Node::Break(_) => None,
            Node::ThematicBreak(_) => Some(end),
            Node::Code(c) => {
                let s = raw.trim_start();
                if c.value.trim().is_empty() {
                    None
                } else if s.starts_with("```") || s.starts_with("~~~") {
                    Some(start + first_in_source(raw))
                } else {
                    Some(end - s.len() + s.chars().next()?.len_utf8())
                }
            }
            Node::Text(t) => {
                if t.value.trim().is_empty() {
                    return None;
                }
                let s = raw.trim_start();
                if let Some(label) = s.strip_prefix('!').filter(|s| s.starts_with('[')) {
                    if link(label).is_some_and(|n| n > 1) {
                        return Some(end - s.len() + 1);
                    }
                }
                let shown = first_in_source(&text[start..]);
                Some(if shown == 0 { 0 } else { start + shown })
            }
            _ => match n.children() {
                Some(children) => children.iter().find_map(|c| first(c, text)),
                None => Some(start + first_in_source(raw)),
            },
        }
    }
    let tree = formatted(text)?;
    // Some(0) 只用於整段沒有任何可見內容。還沒收齊的語法交回原本的等待判斷。
    match first(&tree, text) {
        None => Some(0),
        Some(0) => None,
        start => start,
    }
}

/// 找開頭記號配對的結尾。標籤可能含方括號，網址可能含括號或跳脫字元。
fn paired(s: &str, left: char, right: char) -> Option<usize> {
    let mut depth = 0;
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if c == left {
            depth += 1;
        } else if c == right {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}

/// `[` 開頭的：整個連結有多長；只是括號就 1；還沒寫完、看不出來是 None
fn link(s: &str) -> Option<usize> {
    // 已經換行，這行沒有完整連結時按原文出字，不能擋住下一行。
    if let Some((line, _)) = s.split_once('\n') {
        return link(line).or(Some(1));
    }
    // 先看左側區間，後面另一個 (a, b] 的右端不屬於它。
    let close = paired(s, '[', ']');
    if let Some(i) = close.filter(|i| s[i + 1..].starts_with('(')) {
        return paired(&s[i + 1..], '(', ')').map(|n| i + n + 2);
    }
    // 只認最外層的逗號和右括號，函式參數 f(x,y) 不算區間。
    let (mut depth, mut comma) = (0, None);
    let label = &s[1..close.unwrap_or(s.len())];
    for (i, c) in label.char_indices() {
        match c {
            '(' => depth += 1,
            ')' if depth > 0 => depth -= 1,
            ')' => {
                if comma.is_some_and(|from| !label[from..i].trim().is_empty()) {
                    return Some(1);
                }
                break;
            }
            ',' | '，' if depth == 0 && !label[..i].trim().is_empty() => {
                comma = Some(i + c.len_utf8())
            }
            _ => {}
        }
    }
    match close {
        Some(i) => (i + 1 < s.len()).then_some(1),
        None => (s.chars().count() > 80).then_some(1),
    }
}

/// 送到了、她還沒接到這一句
pub const CALLING: &str = "在叫她";

/// 等的那一行：在做什麼、過了幾秒。剛開始不寫秒數，久了說一聲還在等
pub fn waited(doing: &str, secs: u64) -> String {
    match secs {
        // 只數秒看起來像卡住：平常兩秒就接到，後端 8 秒沒接到會重新叫她
        6.. if doing == CALLING => format!("她還沒接到，還在叫她…（{secs} 秒）"),
        0..3 => format!("{doing}…"),
        3..25 => format!("{doing}…（{secs} 秒）"),
        _ => format!("{doing}…（{secs} 秒，比平常久，還在等）"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 她還沒接到的話要說_不能只數秒() {
        assert_eq!(waited(CALLING, 2), "在叫她…");
        assert_eq!(waited(CALLING, 5), "在叫她…（5 秒）");
        assert_eq!(waited(CALLING, 22), "她還沒接到，還在叫她…（22 秒）");
        assert_eq!(waited("她在想", 22), "她在想…（22 秒）");
    }

    #[test]
    fn 一段一段來的字_平滑長出來_不切開字() {
        let text = "第一句。😀 second".repeat(20);
        let (mut at, mut n) = (0, 0);
        while at < text.len() {
            let to = step(&text, at, TICK_MS);
            assert!(to > at && text.is_char_boundary(to));
            (at, n) = (to, n + 1);
        }
        assert!((8..80).contains(&n), "一大段也在幾秒內出完：{n} 步");
        assert_eq!(step("好", 3, TICK_MS), 3);
        assert_eq!(step("換短了", 100, TICK_MS), 9);
    }

    #[test]
    fn 不到一秒寫完的_也看得出一個字一個字長() {
        let text = "台積電今天外資賣超，".repeat(10);
        let (mut at, mut ms) = (0, 0);
        while at < text.len() {
            (at, ms) = (step(&text, at, TICK_MS), ms + TICK_MS);
        }
        assert!((1000..6000).contains(&ms), "{ms}");
    }

    #[test]
    fn 畫面卡住一秒_不會整段一次跳出來() {
        let text = "台積電今天外資賣超，".repeat(10);
        let to = step(&text, 18, 1000);
        assert!(to > 18 && to < text.len() * 35 / 100, "{to}");
    }

    #[test]
    fn 換成存好的那則_從顯示到的地方接著長() {
        let reply = "先看**重點**，再看數字。";
        let at = "先看**重點**".len();
        assert_eq!(resume(reply, reply, reply, at), at);
        assert_eq!(resume(reply, reply, "", 0), 0, "一整段一起到的從頭長");
        let body = format!("上一則。\n\n{reply}");
        assert_eq!(resume(&body, reply, reply, at), "上一則。\n\n".len() + at);
        assert_eq!(
            resume(reply, reply, "改掉的舊字", 6),
            0,
            "存好的跟寫到一半的不同"
        );
        assert_eq!(resume("別人的", reply, reply, at), "別人的".len());
        assert_eq!(resume(reply, "", "", 0), reply.len());
        let mid = resume(reply, reply, reply, 4);
        assert!(reply.is_char_boundary(mid));
    }

    #[test]
    fn 寫到哪裡停_都不露記號() {
        let all = "先看 **重點**：`a[0]`，見 [Wiki 頁](/wiki/x)。\n- 一\n1. [2] 二";
        for i in 0..=all.len() {
            let t = tidy(all, i);
            assert!(t.matches('*').count().is_multiple_of(4), "{t}");
            assert!(t.matches('`').count().is_multiple_of(2), "{t}");
            assert!(!t.contains("](") || t.contains("](/wiki/x)"), "{t}");
            assert!(!t.contains("[Wiki") || t.contains("](/wiki/x)"), "{t}");
            // 只動尾巴
            let same = t.trim_end_matches(['*', '`']);
            assert!(all.starts_with(same), "{t}");
        }
        assert_eq!(tidy(all, all.len()), all);
        assert_eq!(tidy("**重", 5), "**重**");
        assert_eq!(tidy("好 **", 6), "好 ");
        assert_eq!(tidy("好 *", 5), "好 ");
        assert_eq!(tidy("**重點*", 9), "**重點**");
        let code = "```\nlet a = b[1\n";
        assert_eq!(tidy(code, code.len()), code, "程式碼裡照原樣");
    }

    #[test]
    fn 後端會等就馬上再問_不會等就隔一秒() {
        assert_eq!(ask_again(None, None, 20), POLL_MS);
        assert_eq!(ask_again(None, Some("1"), 20), SOON_MS);
        assert_eq!(ask_again(Some("1"), Some("2"), 20), SOON_MS);
        assert_eq!(ask_again(Some("2"), Some("2"), 8000), SOON_MS);
        assert_eq!(ask_again(Some("2"), Some("2"), 20), POLL_MS, "不要一直打");
        assert!(hold(None).is_empty());
        assert_eq!(hold(Some("3")), [("rev", "3".into()), ("wait", "8".into())]);
    }

    #[test]
    fn 等久了寫幾秒() {
        assert_eq!(waited("她在想", 1), "她在想…");
        assert_eq!(waited("她在想", 7), "她在想…（7 秒）");
        assert!(waited("她在想", 40).contains("還在等"));
    }
}
