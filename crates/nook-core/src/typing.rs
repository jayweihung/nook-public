//! 等回答、邊寫邊出字（#1192）：Natasha、老師舉手，電腦、手機同一套。後端一段一段給，這裡把它攤成平滑長出來的字，
//! 還沒有字的時候寫她在做什麼、過了幾秒。計時和畫在各平台：每 [`TICK_MS`] 叫一次 [`step`]，畫 [`tidy`] 過的前段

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

/// 寫到一半的 markdown 前段：最後一行沒寫完的連結先不出現、沒關的粗體和反引號補上，不露記號。
/// 只動尾巴，前面的位置不變
pub fn tidy(text: &str, shown: usize) -> String {
    let text = &text[..floor(text, shown)];
    let start = text.rfind('\n').map_or(0, |i| i + 1);
    let (head, line) = text.split_at(start);
    if head
        .lines()
        .filter(|l| l.trim_start().starts_with("```"))
        .count()
        % 2
        == 1
    {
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
        match c {
            '`' => code = !code,
            '*' if !code && rest.starts_with("**") => {
                bold = !bold;
                i += 1;
            }
            '[' if !code => match link(rest) {
                Some(n) => i += n - 1,
                None => {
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

/// `[` 開頭的：整個連結有多長；只是括號就 1；還沒寫完、看不出來是 None
fn link(s: &str) -> Option<usize> {
    let Some(close) = s.find(']') else {
        // 太長的不會是連結的字
        return (s.chars().count() > 80).then_some(1);
    };
    match s[close + 1..].chars().next() {
        None => None,
        Some('(') => s[close..].find(')').map(|n| close + n + 1),
        Some(_) => Some(1),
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
