//! 她寫出來的字一路切成一句一句拿去念（[`Speech`]），麥克風的聲音整理成聽寫要的樣子（[`to_listen`]、[`wav`]）。

use std::ops::Range;

/// 念稿一次的上限（後端 SayIn.text）
pub const TTS_MAX: usize = 200;
/// 聽寫一次的上限（後端 LISTEN_MAX_BYTES，約 60 秒 16kHz 單聲道 WAV）
pub const LISTEN_MAX: usize = 2 * 1024 * 1024;
/// 錄音最長秒數
pub const RECORD_MAX_S: usize = 60;
/// 聽寫送的取樣率
pub const LISTEN_RATE: u32 = 16_000;

/// 句子結尾
fn ends(c: char) -> bool {
    matches!(c, '。' | '！' | '？' | '!' | '?' | '；' | ';' | '\n' | '…')
}

/// `[文字](網址)` 從 `](` 的 `(` 起：網址收在哪（byte，含右括號）。括號要成對（epubcfi 裡有）
pub enum Dest {
    End(usize),
    /// 串流還沒寫到右括號
    Open,
    /// 不是連結：網址裡不會有空白
    No,
}

pub fn dest(s: &str) -> Dest {
    // `(<網址>)`：網址裡可以有空白
    if let Some(end) = s.strip_prefix("(<").and_then(|r| r.find(">)")) {
        return Dest::End(end + 4);
    }
    let mut deep = 0;
    for (i, c) in s.char_indices() {
        match c {
            '(' => deep += 1,
            ')' if deep == 1 => return Dest::End(i + 1),
            ')' => deep -= 1,
            c if c.is_whitespace() => return Dest::No,
            _ => {}
        }
    }
    Dest::Open
}

/// `$…$`、`$$…$$` 從第一個 `$` 起：收在哪（byte，含結尾的 `$`）。照 pandoc 的規矩分辨錢號；
/// 一行（`$$` 是一段）寫完、或寫到「。」還沒收就不是算式
fn math(s: &str) -> Dest {
    if let Some(r) = s.strip_prefix("$$") {
        return match (r.find("$$"), r.contains("\n\n")) {
            (Some(n), _) => Dest::End(n + 4),
            (None, true) => Dest::No,
            _ => Dest::Open,
        };
    }
    let mut last = ' ';
    let mut it = s[1..].char_indices().peekable();
    while let Some((i, c)) = it.next() {
        match c {
            '\n' | '。' | '`' => return Dest::No,
            c if i == 0 && c.is_whitespace() => return Dest::No,
            '$' if !last.is_whitespace() && last != '\\' => match it.peek() {
                Some((_, n)) if n.is_ascii_digit() => {}
                _ => return Dest::End(i + 2),
            },
            _ => {}
        }
        last = c;
    }
    Dest::Open
}

/// 反引號裡的程式（`` `$dumpfile` ``）從第一個反引號起：收在哪。一行寫完、或寫到「。」還沒收就不是
fn code(s: &str) -> Dest {
    let n = s.len() - s.trim_start_matches('`').len();
    let line = s[n..].find(['\n', '。']);
    match s[n..line.map_or(s.len(), |e| n + e)].find(&s[..n]) {
        Some(e) => Dest::End(n + e + n),
        None if line.is_some() => Dest::No,
        None => Dest::Open,
    }
}

/// 這個 `$` 是不是算式的開頭（`\$` 是錢號）
fn opens(before: &str) -> bool {
    !before.ends_with('\\')
}

/// 算式換成念得出來的話（「2 分之 1」「x 平方 小於等於 10」）；認不得的寫法、太長的只說「算式」，看畫面就好
fn spoken(tex: &str) -> String {
    const LONG: usize = 60;
    let mut p = Tex {
        rest: tex,
        deep: 0,
        given: tex.matches('|').count() == 1,
    };
    match p.run() {
        Some(t) if p.rest.is_empty() && t.chars().count() <= LONG => {
            t.split_whitespace().collect::<Vec<_>>().join(" ")
        }
        _ => "算式".into(),
    }
}

struct Tex<'a> {
    rest: &'a str,
    deep: usize,
    /// 只有一條 `|`：P(A|B) 的「給定」；兩條是絕對值，念不清楚
    given: bool,
}

impl Tex<'_> {
    fn next(&mut self) -> Option<char> {
        let c = self.rest.chars().next()?;
        self.rest = &self.rest[c.len_utf8()..];
        Some(c)
    }

    /// 念到這一層的 `}`（留著不吃）或結尾；認不得就是 `None`
    fn run(&mut self) -> Option<String> {
        let mut out = String::new();
        while !self.rest.is_empty() && !self.rest.starts_with('}') {
            self.one(&mut out)?;
        }
        Some(out)
    }

    /// 指令、`^`、`_` 後面的那一份：`{…}` 或一個字
    fn arg(&mut self) -> Option<String> {
        // 別人寫的字：括號、`^` 一直套下去不能把堆疊用完
        if self.deep > 20 {
            return None;
        }
        self.deep += 1;
        self.rest = self.rest.trim_start();
        let t = if self.rest.starts_with('{') {
            self.next();
            let t = self.run()?;
            (self.next()? == '}').then_some(t)?
        } else {
            let mut out = String::new();
            self.one(&mut out)?;
            out
        };
        self.deep -= 1;
        Some(t.trim().into())
    }

    /// 後面接著 `c`（`_`、`^`）就念它的那一份
    fn after(&mut self, c: char) -> Option<Option<String>> {
        match self.rest.trim_start().strip_prefix(c) {
            Some(r) => {
                self.rest = r;
                self.arg().map(Some)
            }
            None => Some(None),
        }
    }

    fn one(&mut self, out: &mut String) -> Option<()> {
        let c = self.rest.chars().next()?;
        let say = match c {
            '{' => self.arg()?,
            '\\' => {
                self.next();
                return self.command(out);
            }
            _ => {
                self.next();
                match c {
                    '^' => match self.arg()?.as_str() {
                        "2" => " 平方 ".into(),
                        "3" => " 立方 ".into(),
                        "T" => " 轉置 ".into(),
                        "度" => " 度 ".into(),
                        n => format!(" 的 {n} 次方 "),
                    },
                    '_' => format!(" {} ", self.arg()?),
                    '-' if out.trim().is_empty() || out.ends_with(['(', '，']) => "負 ".into(),
                    '-' => " 減 ".into(),
                    '+' => " 加 ".into(),
                    '*' => " 乘 ".into(),
                    '/' => " 除以 ".into(),
                    '=' => " 等於 ".into(),
                    '<' => " 小於 ".into(),
                    '>' => " 大於 ".into(),
                    '|' if self.given => " 給定 ".into(),
                    '~' => " ".into(),
                    '|' | '&' | '#' | '%' => return None,
                    c => c.to_string(),
                }
            }
        };
        out.push_str(&say);
        Some(())
    }

    fn command(&mut self, out: &mut String) -> Option<()> {
        let n = (self.rest)
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(self.rest.len());
        let (name, rest) = self.rest.split_at(n);
        self.rest = rest;
        let say = match name {
            "" => match self.next()? {
                ',' | ';' | ':' | '!' | ' ' | '{' | '}' => " ",
                '%' => "%",
                _ => return None,
            },
            "frac" | "dfrac" | "tfrac" => {
                let (a, b) = (self.arg()?, self.arg()?);
                out.push_str(&format!(" {b} 分之 {a} "));
                return Some(());
            }
            "sqrt" => {
                if self.rest.starts_with('[') {
                    return None;
                }
                let a = self.arg()?;
                out.push_str(&format!(" 根號 {a} "));
                return Some(());
            }
            "text" | "mathrm" | "mathbf" | "mathbb" | "mathcal" | "mathit" | "operatorname"
            | "boldsymbol" | "bm" | "hat" | "bar" | "vec" | "tilde" => {
                let a = self.arg()?;
                out.push_str(&format!(" {a} "));
                return Some(());
            }
            // 「i 等於 1 到 n 的總和」
            "sum" | "prod" | "int" => {
                let (from, to) = (self.after('_')?, self.after('^')?);
                let what = match name {
                    "sum" => "總和",
                    "prod" => "連乘",
                    _ => "積分",
                };
                out.push_str(&match (from, to) {
                    (Some(a), Some(b)) => format!(" {a} 到 {b} 的{what} "),
                    (Some(a), None) => format!(" {a} 的{what} "),
                    (None, None) => format!(" {what} "),
                    (None, Some(_)) => return None,
                });
                return Some(());
            }
            "left" | "right" | "big" | "Big" | "bigl" | "bigr" | "quad" | "qquad"
            | "displaystyle" | "langle" | "rangle" => " ",
            "mid" => " 給定 ",
            "times" | "cdot" | "odot" => " 乘 ",
            "div" => " 除以 ",
            "pm" => " 正負 ",
            "le" | "leq" => " 小於等於 ",
            "ge" | "geq" => " 大於等於 ",
            "ll" => " 遠小於 ",
            "gg" => " 遠大於 ",
            "ne" | "neq" => " 不等於 ",
            "approx" | "sim" => " 約等於 ",
            "propto" => " 正比於 ",
            "in" => " 屬於 ",
            "to" | "rightarrow" => " 到 ",
            "infty" => " 無限大 ",
            "partial" => " 偏 ",
            "nabla" => " 梯度 ",
            "top" => " T ",
            "circ" => " 度 ",
            "ldots" | "cdots" | "dots" => "…",
            // 字母和函數照名字念
            "alpha" | "beta" | "gamma" | "delta" | "epsilon" | "varepsilon" | "zeta" | "eta"
            | "theta" | "lambda" | "mu" | "nu" | "xi" | "pi" | "rho" | "sigma" | "tau" | "phi"
            | "varphi" | "chi" | "psi" | "omega" | "Gamma" | "Delta" | "Theta" | "Lambda"
            | "Pi" | "Sigma" | "Phi" | "Psi" | "Omega" | "log" | "ln" | "exp" | "sin" | "cos"
            | "tan" | "max" | "min" | "lim" | "arg" => {
                out.push_str(&format!(" {} ", name.trim_start_matches("var")));
                return Some(());
            }
            _ => return None,
        };
        out.push_str(say);
        Some(())
    }
}

/// 念的時候不要念出來的：連結的網址（只念連結的字）、markdown 記號；算式換成念得出來的話
pub fn speakable(s: &str) -> String {
    let mut plain = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find(['$', '`']) {
        plain.push_str(&rest[..i]);
        if rest[i..].starts_with('`') {
            // 程式照原樣念，裡面的 `$` 不是算式
            let n = match code(&rest[i..]) {
                Dest::End(n) => n,
                _ => 1,
            };
            plain.push_str(&rest[i..i + n]);
            rest = &rest[i + n..];
            continue;
        }
        match math(&rest[i..]) {
            Dest::End(n) if opens(&rest[..i]) => {
                plain.push_str(&spoken(rest[i..i + n].trim_matches('$')));
                rest = &rest[i + n..];
            }
            _ => {
                plain.push('$');
                rest = &rest[i + 1..];
            }
        }
    }
    plain.push_str(rest);
    let s = plain.as_str();
    let mut text = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("](") {
        text.push_str(&rest[..i]);
        rest = match dest(&rest[i + 1..]) {
            Dest::End(n) => &rest[i + 1 + n..],
            _ => &rest[i + 1..],
        };
    }
    text.push_str(rest);
    // 夾在英數中間的底線是檔名、訊號名（nand2_tb.v），不是 markdown 記號
    let word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
    let name = |i: usize| {
        word(text[..i].trim_end_matches('_').chars().next_back())
            && word(text[i..].trim_start_matches('_').chars().next())
    };
    let text = (text.char_indices())
        .filter(|&(i, c)| match c {
            '_' => name(i),
            _ => !matches!(c, '*' | '#' | '`' | '>' | '[' | ']'),
        })
        .map(|(_, c)| c)
        .collect::<String>();
    let text = text.trim();
    // 清單的「- 」
    text.strip_prefix("- ").unwrap_or(text).trim().to_string()
}

/// 超過念稿上限的一句：在上限內最後一個逗號切，沒有就硬切（後端超過上限回 422）
pub fn chunks(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = s;
    while rest.chars().count() > TTS_MAX {
        let end = rest
            .char_indices()
            .nth(TTS_MAX)
            .map_or(rest.len(), |(i, _)| i);
        let at = rest[..end]
            .rfind(['，', ',', '、', '：', ':', ' '])
            .map(|i| i + rest[i..].chars().next().map_or(1, char::len_utf8))
            .filter(|&i| i > 0)
            .unwrap_or(end);
        out.push(rest[..at].trim().to_string());
        rest = &rest[at..];
    }
    out.push(rest.trim().to_string());
    out
}

/// 只有一個字（「好。」）
fn one(s: &str) -> bool {
    s.chars().filter(|c| c.is_alphanumeric()).count() == 1
}

/// 串流中的回覆一路切成可以念的句子：`feed` 每次給到目前為止的全文，回新寫完的句子；
/// `done` 時連最後沒句號的那段也交出來。英文的 `.` 後面要有空白才算一句
#[derive(Debug, Default)]
pub struct Speech {
    /// 已經切出去的位置（byte）
    taken: usize,
}

impl Speech {
    pub fn feed(&mut self, text: &str, done: bool) -> Vec<String> {
        self.feed_at(text, done)
            .into_iter()
            .map(|(s, _)| s)
            .collect()
    }

    /// 同 [`Speech::feed`]，每句帶它在 `text` 裡的位置（byte，去頭尾空白，含 markdown 記號）：
    /// 念到哪句就在回答裡標出哪句（#917）。一句太長切成幾段念的，每段都是整句的位置
    pub fn feed_at(&mut self, text: &str, done: bool) -> Vec<(String, Range<usize>)> {
        // 後端只會越寫越長；不是同一段（重新開始、被改寫）就從頭
        if self.taken > text.len() || !text.is_char_boundary(self.taken) {
            self.taken = 0;
        }
        let base = self.taken;
        let rest = &text[base..];
        let mut out = Vec::new();
        let mut start = 0;
        // 連結的網址裡也有 `!` `?`（epubcfi、https），整段跳過不斷句
        let mut skip = 0;
        let mut it = rest.char_indices().peekable();
        while let Some((i, c)) = it.next() {
            if i < skip {
                continue;
            }
            // 表格不念：格子一個一個念出來聽不懂，看字就好
            if c == '|' && rest[start..i].trim().is_empty() {
                match rest[i..].find('\n') {
                    Some(n) => (start, skip) = (i + n, i + n),
                    None if done => {
                        start = rest.len();
                        break;
                    }
                    None => break,
                }
                continue;
            }
            // 程式碼區塊也不念；一行寫完的 ```x``` 不是區塊
            if c == '`' && rest[start..i].trim().is_empty() && rest[i..].starts_with("```") {
                let line = rest[i..].find('\n').map(|n| i + n);
                if !rest[i + 3..line.unwrap_or(rest.len())].contains('`') {
                    // 收尾那行可以縮排（清單裡的程式碼）；沒有下一行就還沒收
                    let mut at = line.map_or(rest.len(), |n| n + 1);
                    let shut = rest[at..].split_inclusive('\n').find_map(|l| {
                        at += l.len();
                        l.trim_start().starts_with("```").then_some(at)
                    });
                    match shut {
                        Some(n) => (start, skip) = (n, n),
                        None => {
                            // 還沒收尾：停在開頭等；寫完了還沒收，後面都是程式碼
                            start = if done { rest.len() } else { i };
                            break;
                        }
                    }
                    continue;
                }
            }
            let end = i + c.len_utf8();
            // 反引號裡的 `!`、`;`、`$` 不斷句、不是算式
            if c == '`' {
                match code(&rest[i..]) {
                    Dest::End(n) => skip = i + n,
                    Dest::Open if !done => break,
                    _ => {}
                }
                continue;
            }
            // 算式裡的 `!`、`;` 不斷句
            if c == '$' && opens(&rest[..i]) {
                match math(&rest[i..]) {
                    Dest::End(n) => skip = i + n,
                    Dest::Open if !done => break,
                    _ => {}
                }
                continue;
            }
            if c == ']' && rest[end..].starts_with('(') {
                match dest(&rest[end..]) {
                    Dest::End(n) => skip = end + n,
                    Dest::Open if !done => break,
                    _ => {}
                }
                continue;
            }
            // 清單的「1.」不是一句：前面要有字
            let stop = ends(c)
                || (c == '.'
                    && it.peek().is_some_and(|(_, n)| n.is_whitespace())
                    && rest[start..i].chars().any(char::is_alphabetic));
            // 連續的結尾符號（「？！」「……」）算同一句
            if stop && !it.peek().is_some_and(|&(_, n)| ends(n)) {
                // 「好。」單獨念常常聽不出來（#1314）：跟同一行的下一句一起念
                if c != '\n' && one(&speakable(&rest[start..end])) {
                    continue;
                }
                out.push(start..end);
                start = end;
            }
        }
        if done && start < rest.len() {
            out.push(start..rest.len());
            start = rest.len();
        }
        self.taken += start;
        out.into_iter()
            .map(|r| (speakable(&rest[r.clone()]), r))
            .filter(|(s, _)| s.chars().any(char::is_alphanumeric))
            .flat_map(|(s, r)| {
                let raw = &rest[r.clone()];
                let a = base + r.start + (raw.len() - raw.trim_start().len());
                let at = a..a + raw.trim().len();
                chunks(&s).into_iter().map(move |c| (c, at.clone()))
            })
            .collect()
    }
}

/// 16kHz 單聲道 s16 → WAV（聽寫送這個；60 秒約 1.9MB，在 2MB 上限內，不另外壓 opus）
pub fn wav(samples: &[i16]) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // 單聲道
    out.extend_from_slice(&LISTEN_RATE.to_le_bytes());
    out.extend_from_slice(&(LISTEN_RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// 麥克風給的（任意取樣率、交錯多聲道 f32）→ 16kHz 單聲道 s16：聲道取平均、線性內插
pub fn to_listen(input: &[f32], rate: u32, channels: usize) -> Vec<i16> {
    let channels = channels.max(1);
    let mono: Vec<f32> = input
        .chunks(channels)
        .map(|f| f.iter().sum::<f32>() / f.len() as f32)
        .collect();
    if mono.is_empty() || rate == 0 {
        return Vec::new();
    }
    let step = rate as f64 / LISTEN_RATE as f64;
    let n = ((mono.len() as f64) / step).floor() as usize;
    (0..n)
        .map(|k| {
            let x = k as f64 * step;
            let i = x as usize;
            let f = (x - i as f64) as f32;
            let a = mono[i];
            let b = *mono.get(i + 1).unwrap_or(&a);
            ((a + (b - a) * f).clamp(-1.0, 1.0) * i16::MAX as f32) as i16
        })
        .collect()
}

/// 一段 s16 的音量（RMS，0–1）：念稿時每 1/30 秒給人物的嘴
pub fn rms(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|&s| (s as f64 / 32768.0).powi(2)).sum();
    (sum / samples.len() as f64).sqrt() as f32
}

/// 看開頭幾個字認是不是同一則
const HEAD: usize = 12;

/// 她的回答一則一則念：換了一句問的就從頭切；停下、插話、關掉之後，這則剩的不再念
#[derive(Debug, Default)]
pub struct Reader {
    of: i64,
    /// 這則開頭的幾個字：排著兩句時，問的那句沒變、她換寫下一則了
    head: String,
    speech: Speech,
    quiet: bool,
}

impl Reader {
    /// `of` 是回哪一句的，`text` 她寫到哪、`done` 寫完了；回新的、可以念的幾句。
    /// 沒開聲音也照樣叫（回的丟掉）：中途打開從新的句子念起
    pub fn read(&mut self, of: i64, text: &str, done: bool) -> Vec<String> {
        let head: String = text.chars().take(HEAD).collect();
        let same = head.starts_with(&self.head) || !head.is_empty() && self.head.starts_with(&head);
        if self.of != of || !same {
            *self = Reader {
                of,
                quiet: self.quiet && self.of == of,
                ..Reader::default()
            };
        }
        self.head = head;
        // 存好的那份去掉了尾巴的空行，比念過的短：念完了，不從頭再念一遍
        if self.speech.taken > text.len() {
            return Vec::new();
        }
        let said = self.speech.feed(text, done);
        if self.quiet {
            return Vec::new();
        }
        said
    }

    pub fn hush(&mut self) {
        self.quiet = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // mutation：不併 → 「好。」單獨一句；換行的也併 → 表格念出來；寫完了不交出來 → 最後的「好。」不見
    #[test]
    fn 只有一個字的跟下一句一起念() {
        for (all, want) in [
            ("好。我們先看圖。", vec!["好。我們先看圖。"]),
            (
                "先看圖。對！再來呢？嗯。",
                vec!["先看圖。", "對！再來呢？", "嗯。"],
            ),
            ("**好**。我們看。", vec!["好。我們看。"]),
            ("好的。我們看。", vec!["好的。", "我們看。"]),
            (
                "好。\n\n| 表 | 格 |\n|---|---|\n看完了。",
                vec!["好。", "看完了。"],
            ),
            ("好。\n```\na;\n```\n看完了。", vec!["好。", "看完了。"]),
        ] {
            for step in [1, 400] {
                let (mut s, mut got) = (Speech::default(), Vec::new());
                for n in (0..all.len()).step_by(step) {
                    if all.is_char_boundary(n) {
                        got.extend(s.feed_at(&all[..n], false));
                    }
                }
                got.extend(s.feed_at(all, true));
                let (said, at): (Vec<_>, Vec<_>) = got.into_iter().unzip();
                assert_eq!(said, want, "一次 {step} byte");
                assert!(at.iter().all(|r| all.get(r.clone()).is_some()));
            }
        }
    }

    #[test]
    fn 表格不念_前後的句子照念() {
        let all = "外資在買。\n\n| 股票 | 說明 |\n|---|---|\n| [台積電](stock:tw:2330) | 連三天買。今天最多 |\n\n以上是公開行情。\n| 沒寫完";
        for step in [1, 7, 400] {
            let (mut s, mut got) = (Speech::default(), Vec::new());
            for n in (0..all.len()).step_by(step) {
                if all.is_char_boundary(n) {
                    got.extend(s.feed(&all[..n], false));
                }
            }
            got.extend(s.feed(all, true));
            assert_eq!(got, ["外資在買。", "以上是公開行情。"], "一次 {step} byte");
        }
    }

    #[test]
    fn 一則念一遍_停下後這則不念_下一則照念() {
        let mut r = Reader::default();
        assert_eq!(r.read(1, "可以。先", false), ["可以。"]);
        assert_eq!(r.read(1, "可以。先看這檔。", true), ["先看這檔。"]);
        assert!(r.read(1, "可以。先看這檔。", true).is_empty());
        assert_eq!(r.read(2, "第二句。", false), ["第二句。"]);
        r.hush();
        assert!(r.read(2, "第二句。還有。", true).is_empty());
        assert_eq!(r.read(3, "第三句。", false), ["第三句。"]);
    }

    #[test]
    fn 存好時尾巴變短不重念_同一句問的換了一則從頭念() {
        let mut r = Reader::default();
        assert_eq!(r.read(1, "先看這檔。\n\n", false), ["先看這檔。"]);
        assert!(r.read(1, "先看這檔。", true).is_empty());
        // 排著的下一則：同一句問的，字從頭來
        assert!(r.read(1, "", false).is_empty());
        assert_eq!(r.read(1, "另外一件事。", false), ["另外一件事。"]);
        r.hush();
        assert!(r.read(1, "停了之後換一則。", true).is_empty());
    }

    #[test]
    fn 串流一路切句() {
        let mut s = Speech::default();
        assert!(s.feed("你好", false).is_empty());
        assert_eq!(s.feed("你好。這本", false), ["你好。"]);
        assert_eq!(
            s.feed("你好。這本書在講什麼？！還有", false),
            ["這本書在講什麼？！"]
        );
        assert_eq!(
            s.feed("你好。這本書在講什麼？！還有 **一點**", true),
            ["還有 一點"]
        );
        assert!(s
            .feed("你好。這本書在講什麼？！還有 **一點**", true)
            .is_empty());
    }

    #[test]
    fn 每句帶原文位置_串流和收尾接得上() {
        let half = "先看**波形**。\n\n- 再看[這裡](wiki:a)。最後";
        let all = "先看**波形**。\n\n- 再看[這裡](wiki:a)。最後收尾";
        let mut s = Speech::default();
        let mut got = s.feed_at(half, false);
        got.extend(s.feed_at(all, true));
        let raw: Vec<_> = got
            .iter()
            .map(|(s, r)| (s.as_str(), &all[r.clone()]))
            .collect();
        assert_eq!(
            raw,
            [
                ("先看波形。", "先看**波形**。"),
                ("再看這裡。", "- 再看[這裡](wiki:a)。"),
                ("最後收尾", "最後收尾")
            ]
        );
        // 太長切成兩段念：兩段都標整句
        let long = format!("{}，{}。", "字".repeat(150), "字".repeat(150));
        let got = Speech::default().feed_at(&long, false);
        assert_eq!(got.len(), 2);
        assert!(got.iter().all(|(_, r)| *r == (0..long.len())));
    }

    #[test]
    fn 英文句點後面要空白_純符號不念() {
        let mut s = Speech::default();
        assert_eq!(s.feed("3.14 is pi. Next", false), ["3.14 is pi."]);
        assert!(Speech::default().feed("……\n", true).is_empty());
    }

    // mutation：底線一律拿掉 → 念稿列的 nand2_tb.v 變成 nand2tb.v（#1001）
    #[test]
    fn 檔名的底線留著_強調的底線不念() {
        assert_eq!(
            Speech::default().feed("看 `nand2_tb.v` 的 a__b，_重點_ 在 __here__。", true),
            ["看 nand2_tb.v 的 a__b，重點 在 here。"]
        );
    }

    #[test]
    fn 清單的號碼跟後面同一句() {
        let mut s = Speech::default();
        assert_eq!(
            s.feed("兩件事：\n1. 先看波形。\n2. 再看 RTL。\n", false),
            ["兩件事：", "1. 先看波形。", "2. 再看 RTL。"]
        );
        // 沒號碼的清單：「- 」不念
        assert_eq!(
            Speech::default().feed("兩件事：\n- 先看**波形**。\n- 再看 RTL。\n", false),
            ["兩件事：", "先看波形。", "再看 RTL。"]
        );
    }

    #[test]
    fn 連結只念字_網址裡的驚嘆號不斷句() {
        let mut s = Speech::default();
        // 網址還沒寫完：先不切，等它收尾
        assert!(s
            .feed("看[第三章](book:7#cfi=epubcfi(/6/4!/4", false)
            .is_empty());
        let all = "看[第三章](book:7#cfi=epubcfi(/6/4!/4))那句。再看[這裡](media:a@1200)。";
        assert_eq!(s.feed(all, false), ["看第三章那句。", "再看這裡。"]);
        // 寫到一半就結束、不是連結的括號：照樣念
        assert_eq!(
            Speech::default().feed("a[0](第 1 個)。好", true),
            ["a0(第 1 個)。", "好"]
        );
        assert_eq!(Speech::default().feed("看[這](book:1", true).len(), 1);
    }

    #[test]
    fn 算式換成念得出來的話() {
        for (md, want) in [
            (r"機率是 $\frac{1}{2}$。", "機率是2 分之 1。"),
            (r"$x^2 \le 10$。", "x 平方 小於等於 10。"),
            (
                r"$-a_{i} + b \times 3 \ne \sqrt{d_k}$。",
                "負 a i 加 b 乘 3 不等於 根號 d k。",
            ),
            (r"$W^T$ 和 $\varepsilon$。", "W 轉置 和 epsilon。"),
            // 認不得的、排版用的、太長的：看畫面
            (r"$\begin{matrix}1&2\end{matrix}$。", "算式。"),
            (r"$\foo{1}$。", "算式。"),
            (r"$\frac{1}{2$。", "算式。"),
            (r"$\sum_{i=1}^{n} x_i$。", "i 等於 1 到 n 的總和 x i。"),
            (r"轉 $90^\circ$。", "轉 90 度。"),
            (r"$P(A|B)$。", "P(A 給定 B)。"),
            (r"$|x|$。", "算式。"),
            // 反引號裡的 `$` 是程式，不是算式；裡面的分號不斷句
            (
                "先用 `$dumpfile` 指定檔名，再用 `$dumpvars` 選訊號。",
                "先用 $dumpfile 指定檔名，再用 $dumpvars 選訊號。",
            ),
            (
                r#"用 `$display("%d", a);` 印出來，再用 `$finish` 停。"#,
                r#"用 $display("%d", a); 印出來，再用 $finish 停。"#,
            ),
            ("`$HOME/bin` 和 `$PATH`。", "$HOME/bin 和 $PATH。"),
            // 錢號照舊
            ("從 $5 漲到 $10。", "從 $5 漲到 $10。"),
            (r"\$x$ 好。", r"\$x$ 好。"),
        ] {
            let got = Speech::default().feed(md, false).concat();
            assert_eq!(got.replace("是 2", "是2"), want, "{md}");
        }
        // 算式裡的驚嘆號、分號不斷句；`$$` 換行也是同一條
        assert_eq!(
            Speech::default().feed("共 $n!; m$ 種。$$\na = b\n$$\n好。", true),
            ["共 n!; m 種。", "a 等於 b", "好。"]
        );
        // 還沒寫完先等，寫完一次念；錢號到「。」就知道不是算式
        let mut s = Speech::default();
        assert!(s.feed("看 $a!", false).is_empty());
        assert_eq!(s.feed("看 $a!$。", false), ["看 a!。"]);
        assert_eq!(Speech::default().feed("花了 $5，好。", false).len(), 1);
        // 括號套很深不會當掉
        for s in ["{", "^", "_", r"\sqrt", r"\frac", r"\sum_"] {
            let deep = format!("$x{}2$。", s.repeat(20_000));
            assert_eq!(Speech::default().feed(&deep, false), ["算式。"], "{s}");
        }
    }

    #[test]
    fn 程式碼區塊不念() {
        let all = "先看：\n```verilog\nassign y = ~a;\n```\n反相。";
        assert_eq!(Speech::default().feed(all, false), ["先看：", "反相。"]);
        // 一路寫進來：每個長度都餵一次，念的一樣
        let mut s = Speech::default();
        let mut got = Vec::new();
        for (i, _) in all.char_indices().skip(1) {
            got.extend(s.feed(&all[..i], false));
        }
        got.extend(s.feed(all, true));
        assert_eq!(got, ["先看：", "反相。"]);
        // 清單裡的縮排：後面照念
        let list = "1. 寫：\n   ```verilog\n   assign y = a;\n   ```\n2. 再看波形。\n最後收尾。";
        assert_eq!(
            Speech::default().feed(list, true),
            ["1. 寫：", "2. 再看波形。", "最後收尾。"]
        );
        // 一個字一個字寫進來，念的跟一次給的一樣
        for all in [
            list,
            "用 `$display(\"%d\", a);` 印，再用 `$finish` 停！花 $5。看 $a!$ 和 ```a```。",
            "一個沒收的 ` 反引號。下一句。\n再一句。",
        ] {
            let mut s = Speech::default();
            let mut got = Vec::new();
            for (i, _) in all.char_indices().skip(1) {
                got.extend(s.feed(&all[..i], false));
            }
            got.extend(s.feed(all, true));
            assert_eq!(got, Speech::default().feed(all, true));
        }
        // 沒收尾就結束：後面都是程式碼；一行寫完的照念
        assert_eq!(Speech::default().feed("好。\n```\na;\nb;", true), ["好。"]);
        assert_eq!(Speech::default().feed("```a```。", true), ["a。"]);
    }

    #[test]
    fn 換了一段就從頭切() {
        let mut s = Speech::default();
        assert_eq!(s.feed("很長的一句話。", false), ["很長的一句話。"]);
        assert_eq!(s.feed("短的。", false), ["短的。"]);
    }

    #[test]
    fn 太長的句子在逗號切且每段不超過上限() {
        let long = format!("{}，{}。", "字".repeat(150), "字".repeat(150));
        let out = Speech::default().feed(&long, false);
        assert_eq!(out.len(), 2);
        assert!(out.iter().all(|s| s.chars().count() <= TTS_MAX));
        let hard = "字".repeat(450);
        let out = Speech::default().feed(&hard, true);
        assert_eq!(
            out.iter().map(|s| s.chars().count()).collect::<Vec<_>>(),
            [200, 200, 50]
        );
    }

    #[test]
    fn wav_標頭和長度() {
        let w = wav(&[0, 1, -1]);
        assert_eq!(w.len(), 44 + 6);
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(w[24..28].try_into().unwrap()), 16_000);
        assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()), 6);
        // 60 秒剛好在聽寫上限內
        assert!(wav(&vec![0; LISTEN_RATE as usize * RECORD_MAX_S]).len() <= LISTEN_MAX);
    }

    #[test]
    fn 轉成16k單聲道() {
        // 48kHz 立體聲 0.1 秒 → 16kHz 1600 個
        let st: Vec<f32> = (0..4800).flat_map(|_| [0.5, 0.5]).collect();
        let m = to_listen(&st, 48_000, 2);
        assert_eq!(m.len(), 1600);
        assert!(m.iter().all(|&s| (s - 16383).abs() <= 1));
        assert!(to_listen(&[], 48_000, 2).is_empty());
    }

    #[test]
    fn 音量() {
        assert_eq!(rms(&[]), 0.0);
        assert!((rms(&[16384, -16384]) - 0.5).abs() < 1e-3);
    }
}
