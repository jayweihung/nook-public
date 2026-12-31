//! Wiki 頁的 LaTeX 數學式（#889）：`$…$`、`$$…$$` 換成看得懂的樣子，電腦版和手機共用。
//! - 夾在句子裡、簡單的換成 Unicode（`$A^T x=b$` → Aᵀx = b），跟內文同一個字型，選得到、複製得到
//! - 其他的用 RaTeX（MIT、純 Rust、不連網）排版，字形輸出成線條，畫成跟著內文字級和顏色的 SVG
//! - 排不出來的留原文；程式碼、錢號（`$20`）不動

use crate::wiki::escape_text;
use common_pad::tex::{self, face, MAX_TEX};
use ratex_types::color::Color;
use ratex_types::display_item::{DisplayItem, DisplayList};
use ratex_types::path_command::PathCommand;
use std::collections::HashMap;
use std::fmt::Write;
use std::ops::Range;
use std::time::{Duration, Instant};

/// 換上的圖的網址開頭（後面接第幾條）
pub const MATH_URL: &str = "nook-math:";
/// 一頁最多畫幾條不一樣的（再多的換 Unicode，換不了的留原文）、一條最長幾個 byte、一頁最多排多久
const MAX_MATH: usize = 600;
const PAGE_TIME: Duration = Duration::from_secs(2);
/// 數學字型看起來比內文小，放大一點才一樣大（KaTeX 用 1.21）
const SCALE: f32 = 1.15;
/// 四周留一點，字的邊才不會被切掉（千分之一 em）
const PAD: f64 = 40.0;

/// 排好的一條。長度單位是千分之一個數學字（em）
#[derive(Debug, Clone, PartialEq)]
pub struct Math {
    /// LaTeX 原文
    pub tex: String,
    /// 自成一段的（`$$…$$` 獨佔一行）
    pub block: bool,
    width: f64,
    /// 基線以上、以下
    height: f64,
    depth: f64,
    body: String,
}

impl Math {
    /// 給電腦版：`px` 是內文字級、`color` 是內文顏色（`#rrggbb`）。
    /// 電腦版把行內圖的正中間對齊那一行的正中間，所以上面或下面補空白，讓基線跟字對齊
    pub fn svg_px(&self, px: f32, color: &str) -> String {
        // 內文基線在一行正中間下面多少（各系統字型約 0.38 個字）；自成一段的不用對
        let (mut up, mut down) = (self.height + PAD, self.depth + PAD);
        if !self.block {
            let gap = 2.0 * 380.0 / f64::from(SCALE);
            if up - down < gap {
                up = down + gap;
            } else {
                down = up - gap;
            }
        }
        let em = f64::from(px * SCALE) / 1000.0;
        let w = self.width + 2.0 * PAD;
        let size = format!("width=\"{:.2}\" height=\"{:.2}\"", w * em, (up + down) * em);
        self.wrap(&format!("{size} color=\"{color}\""), up, down, color)
    }

    /// 給手機的回答：基線放在字的基線上。`em` 是內文字級幾個像素；回 SVG、整張多寬多高、基線以下多少（像素）
    pub fn svg_line(&self, em: f32, color: &str) -> (String, f32, f32, f32) {
        let (up, down) = (self.height + PAD, self.depth + PAD);
        let k = f64::from(em * SCALE) / 1000.0;
        let (w, h) = ((self.width + 2.0 * PAD) * k, (up + down) * k);
        let size = format!("width=\"{w:.2}\" height=\"{h:.2}\" color=\"{color}\"");
        let svg = self.wrap(&size, up, down, color);
        (svg, w as f32, h as f32, (down * k) as f32)
    }

    /// 給手機的網頁：大小跟著字級（em）、顏色跟著內文
    pub fn svg_em(&self) -> String {
        let (up, down) = (self.height + PAD, self.depth + PAD);
        let em = f64::from(SCALE) / 1000.0;
        let (w, h, v) = ((self.width + 2.0 * PAD) * em, (up + down) * em, -down * em);
        // Android WebView 的 textZoom 只放大字，em 不跟著變；外層行高是 1 的話 lh 就是放大後的字大小。
        // 舊的 WebView 不認得 lh，退回 em
        let size = format!(
            "width=\"{w:.3}em\" height=\"{h:.3}em\" style=\"vertical-align:{v:.3}em;width:{w:.3}lh;height:{h:.3}lh;vertical-align:{v:.3}lh\""
        );
        self.wrap(&size, up, down, "currentColor")
    }

    fn wrap(&self, size: &str, up: f64, down: f64, color: &str) -> String {
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{} {:.0} {:.0} {:.0}\" {size} fill=\"{color}\">{}</svg>",
            -PAD,
            -up,
            self.width + 2.0 * PAD,
            up + down,
            self.body
        )
    }
}

/// 把一段 markdown（不含 ``` 區塊）裡的數學式換掉，畫的放進 [`Maths`]
#[derive(Default)]
pub struct Maths {
    pub list: Vec<Math>,
    /// 行內簡單的（`$x_1$`）也用數學字排；沒開就換成一般字，一頁幾百條才不會慢
    all: bool,
    /// 同一條只排一次
    seen: HashMap<(String, bool), Option<usize>>,
    spent: Duration,
}

impl Maths {
    pub fn replace(&mut self, md: &str) -> String {
        self.swap(md, &find(md)).0
    }

    /// 換好的字，和每一條在 `md`、在換好的字裡各是哪一段
    fn swap(&mut self, md: &str, all: &[Found]) -> (String, Vec<[Range<usize>; 2]>) {
        let mut out = String::with_capacity(md.len());
        let mut moved = Vec::with_capacity(all.len());
        let (mut at, mut line) = (0, 0);
        for f in all {
            // 這一行的開頭：只看上一條之後的，一行很多條也不會每次都掃整行
            line = md[at..f.start].rfind('\n').map_or(line, |i| at + i + 1);
            out.push_str(&md[at..f.start]);
            at = f.end;
            let raw = &md[f.start..f.end];
            let tex = clean(&md[f.start + f.fence..f.end - f.fence]);
            let before = &md[line..f.start];
            let after = md[f.end..].trim_start_matches([' ', '\t', '\r']);
            // 前面只有縮排、引言或清單記號，後面沒別的字：自成一段
            let block = f.fence == 2
                && (after.is_empty() || after.starts_with('\n'))
                && before
                    .trim_matches([' ', '\t', '>', '-', '*', '+'])
                    .is_empty();
            let text =
                || unicode(&tex).map(|t| escape_text(&t).replace('|', "\\|").replace('$', "\\$"));
            let simple = (!block && !self.all).then(text).flatten();
            let mut from = out.len();
            if let Some(t) = simple {
                out.push_str(&t);
                moved.push([f.start..f.end, from..out.len()]);
                continue;
            }
            match self.draw(&tex, block) {
                Some(n) => {
                    // 跟上下的字隔開（前面有引言、清單記號的留在原處）
                    let own = block && before.trim().is_empty();
                    if own {
                        out.truncate(out.len() - before.len());
                        let _ = write!(out, "\n{before}");
                        from = out.len();
                    }
                    let _ = write!(out, "![{}]({MATH_URL}{n})", alt(&tex));
                    if own {
                        out.push('\n');
                    }
                }
                None => out.push_str(&text().unwrap_or_else(|| raw.into())),
            }
            moved.push([f.start..f.end, from..out.len()]);
        }
        out.push_str(&md[at..]);
        (out, moved)
    }

    fn draw(&mut self, tex: &str, block: bool) -> Option<usize> {
        let key = (tex.to_owned(), block);
        if let Some(n) = self.seen.get(&key) {
            return *n;
        }
        if self.list.len() >= MAX_MATH || self.spent >= PAGE_TIME {
            return None;
        }
        let t = Instant::now();
        let m = typeset(tex, block);
        self.spent += t.elapsed();
        let n = m.map(|m| {
            self.list.push(m);
            self.list.len() - 1
        });
        self.seen.insert(key, n);
        n
    }
}

/// 回答（Natasha、老師）排好的樣子（#1498）。`writing` 是還在寫：寫到一半的那條先不給看，收尾了才整條出來
pub struct Answer {
    pub md: String,
    pub maths: Vec<Math>,
    moved: Vec<[Range<usize>; 2]>,
}

impl Answer {
    pub fn new(md: &str, writing: bool) -> Self {
        let (mut all, half) = scan(md);
        let md = &md[..half.filter(|_| writing).unwrap_or(md.len())];
        // 沒收尾的 `$$` 後面還會接著找：截掉之後的那幾條也先不出來
        all.retain(|f| f.end <= md.len());
        let mut maths = Maths {
            all: true,
            ..Default::default()
        };
        let (md, moved) = maths.swap(md, &all);
        Answer {
            md,
            maths: maths.list,
            moved,
        }
    }

    /// 原文的一段（正在念的那句）在排好的字裡是哪一段；切在公式中間的算整條
    pub fn at(&self, said: Range<usize>) -> Range<usize> {
        let to = |i: usize, end: bool| {
            let past = self.moved.partition_point(|[a, _]| a.end <= i);
            if let Some([a, b]) = self.moved.get(past).filter(|[a, _]| a.start < i) {
                debug_assert!(a.contains(&i));
                return if end { b.end } else { b.start };
            }
            let (from, now) = (past.checked_sub(1)).map_or((0, 0), |n| {
                let [a, b] = &self.moved[n];
                (a.end, b.end)
            });
            (now + (i - from)).min(self.md.len())
        };
        if said.is_empty() {
            return 0..0;
        }
        to(said.start, false)..to(said.end, true)
    }
}

/// 課文（不是 markdown）的一段
#[derive(Debug, Clone, PartialEq)]
pub enum Bit {
    Text(String),
    /// `$…$` 裡面的 LaTeX
    Tex(String),
}

/// 課文切成字和公式（#1498）；沒有公式是 None，照一般字畫
pub fn bits(s: &str) -> Option<Vec<Bit>> {
    let all = find(s);
    if all.is_empty() {
        return None;
    }
    let (mut out, mut at) = (Vec::new(), 0);
    for f in all {
        if at < f.start {
            out.push(Bit::Text(s[at..f.start].into()));
        }
        out.push(Bit::Tex(clean(&s[f.start + f.fence..f.end - f.fence])));
        at = f.end;
    }
    if at < s.len() {
        out.push(Bit::Text(s[at..].into()));
    }
    Some(out)
}

/// 給電腦版：課文換成 markdown，公式是 `nook-math:N`。字裡的 markdown 記號都跳脫，畫出來跟原本一樣
pub fn plain(s: &str) -> Option<(String, Vec<Math>)> {
    let mut maths = Maths::default();
    let mut md = String::new();
    for b in bits(s.trim_end())? {
        match b {
            Bit::Tex(tex) => match maths.draw(&tex, false) {
                Some(n) => _ = write!(md, "![{}]({MATH_URL}{n})", alt(&tex)),
                None => literal(&mut md, &format!("${tex}$")),
            },
            Bit::Text(t) => literal(&mut md, &t),
        }
    }
    Some((md, maths.list))
}

/// 標點都跳脫（CommonMark：ASCII 標點前面加 `\\` 就是那個字），換行照留。
/// 行首的空白換成不斷行的：四格會變成程式碼，少一點的會被吃掉
fn literal(out: &mut String, s: &str) {
    for c in s.chars() {
        let head = out.trim_end_matches('\u{a0}');
        let head = head.is_empty() || head.ends_with('\n');
        match c {
            '\n' => out.push_str("\\\n"),
            ' ' if head => out.push('\u{a0}'),
            '\t' if head => out.push_str("\u{a0}\u{a0}\u{a0}\u{a0}"),
            c if c.is_ascii_punctuation() => out.extend(['\\', c]),
            c => out.push(c),
        }
    }
}

/// 只放得下一行字、或要念出來的地方（今天再考的那排）：公式換成一般字，分數寫成 `a/b`、
/// 沒有小字的下標照寫（`Vov`）；還是換不了的寫「…」
pub fn flat(s: &str) -> String {
    let Some(all) = bits(s) else { return s.into() };
    all.into_iter()
        .map(|b| match b {
            Bit::Text(t) => t,
            Bit::Tex(t) => line(&t, true).unwrap_or_else(|| "…".into()),
        })
        .collect()
}

/// 圖的替代文字：LaTeX 原文（給 Natasha 看、念給人聽）。`|` 在表格裡會斷開格子，換成同義的指令
fn alt(tex: &str) -> String {
    let s = tex.replace("\\|", "\\Vert ").replace('|', "\\vert ");
    escape_text(&s).replace('$', "\\$")
}

/// 把 [`Maths::replace`] 放的 `![原文](nook-math:N)` 換成 `with(原文)`；原文還是 markdown 跳脫過的樣子。
/// 拿內文當字用的都從這裡過，粗體旁邊隔開用的看不見的字也在這裡拿掉
pub fn each_alt(md: &str, with: impl Fn(&str) -> String) -> String {
    let md = &md.replace(crate::bold::GAP, "");
    let mark = format!("]({MATH_URL}");
    let mut out = String::with_capacity(md.len());
    let mut rest = md.as_str();
    while let Some(j) = rest.find(&mark) {
        let end = rest[j..].find(')').map(|k| j + k + 1);
        // 原文裡的 [ 都跳脫過，往前第一個 `![` 就是開頭
        match rest[..j].rfind("![").zip(end) {
            Some((i, end)) => {
                out.push_str(&rest[..i]);
                out.push_str(&with(&rest[i + 2..j]));
                rest = &rest[end..];
            }
            None => {
                out.push_str(&rest[..j + mark.len()]);
                rest = &rest[j + mark.len()..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// 拿掉 [`alt`] 加的 markdown 跳脫
pub(crate) fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        out.extend(if c == '\\' { it.next() } else { Some(c) });
    }
    out
}

struct Found {
    start: usize,
    end: usize,
    /// 幾個 `$`
    fence: usize,
}

/// 找出每一條。行內程式碼、`[[連結]]`、網址、`\$` 跳過；`$…$` 照 pandoc 的規矩分辨錢號：
/// 裡面頭尾不能是空白、不跨行、收尾後面不能接英文數字，前面也不能（US$）；`\text{}` 外面有中文的不算
fn find(md: &str) -> Vec<Found> {
    scan(md).0
}

/// [`find`]，再加最後一條寫到一半的從哪裡開始（後面還可能收尾的）
fn scan(md: &str) -> (Vec<Found>, Option<usize>) {
    let mut half = None;
    let b = md.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    // 找過的記住，不會每個 $ 都掃到結尾：這一段、這一行到哪裡，哪裡之前沒有收尾的
    let (mut para, mut line, mut no_code, mut no_block, mut no_link) = (0, 0, 0, 0, 0);
    let end_of = |i: usize, s: &str| md[i..].find(s).map_or(b.len(), |k| i + k);
    while i < b.len() {
        if i >= para {
            para = end_of(i, "\n\n").max(i + 1);
        }
        match b[i] {
            b'\\' => i += 2,
            b'`' => {
                let n = b[i..].iter().take_while(|c| **c == b'`').count();
                i += n;
                if no_code != n {
                    match close_code(b, i, para, n) {
                        Some(e) => i = e,
                        None => no_code = n,
                    }
                }
            }
            b'\n' => {
                no_code = if b.get(i + 1) == Some(&b'\n') {
                    0
                } else {
                    no_code
                };
                i += 1;
            }
            // 網址裡剛好有一對 $ 的，換了連結就壞掉；到空白、括號、引號或中文為止
            b'h' if md[i..].starts_with("http://") || md[i..].starts_with("https://") => {
                let stop = |c: &u8| !c.is_ascii_graphic() || b"()<>[]|\"`".contains(c);
                i += b[i..].iter().take_while(|c| !stop(c)).count();
            }
            b'[' if b.get(i + 1) == Some(&b'[') => {
                if i >= line {
                    line = end_of(i, "\n");
                }
                match (i >= no_link).then(|| md[i..line].find("]]")).flatten() {
                    Some(k) => i += k + 2,
                    None => {
                        no_link = line;
                        i += 2;
                    }
                }
            }
            b'$' if b.get(i + 1) == Some(&b'$') => {
                let close = (i >= no_block && i + 2 <= para).then(|| md[i + 2..para].find("$$"));
                match close.flatten() {
                    Some(k) if !md[i + 2..i + 2 + k].trim().is_empty() => {
                        let end = i + 2 + k + 2;
                        out.push(Found {
                            start: i,
                            end,
                            fence: 2,
                        });
                        i = end;
                    }
                    Some(_) => i += 2,
                    None => {
                        if para == b.len() {
                            half = half.or(Some(i));
                        }
                        no_block = para;
                        i += 2;
                    }
                }
            }
            b'$' => match close_dollar(md, i) {
                Some(end) => {
                    out.push(Found {
                        start: i,
                        end,
                        fence: 1,
                    });
                    i = end;
                }
                None => {
                    if half.is_none() && may_close(md, i) {
                        half = Some(i);
                    }
                    i += 1;
                }
            },
            _ => i += 1,
        }
    }
    (out, half)
}

/// 從這個 `$` 到結尾像是寫到一半的公式：同一行、沒有中文；數字開頭又隔空白的多半是錢（$20 a month）
fn may_close(md: &str, i: usize) -> bool {
    let rest = &md[i + 1..];
    let first = rest.chars().next();
    !(i > 0 && md.as_bytes()[i - 1].is_ascii_alphanumeric())
        && !first.is_some_and(char::is_whitespace)
        && !(first.is_some_and(|c| c.is_ascii_digit()) && rest.contains(' '))
        && !rest.contains(['\n', '$', '`'])
        && rest.len() < MAX_TEX
        && !bare_cjk(rest)
}

fn close_code(b: &[u8], mut i: usize, end: usize, n: usize) -> Option<usize> {
    while i < end {
        let run = b[i..end].iter().take_while(|c| **c == b'`').count();
        if run == n {
            return Some(i + n);
        }
        i += run.max(1);
    }
    None
}

fn close_dollar(md: &str, i: usize) -> Option<usize> {
    let b = md.as_bytes();
    if i > 0 && b[i - 1].is_ascii_alphanumeric() {
        return None;
    }
    let first = *b.get(i + 1)?;
    if first.is_ascii_whitespace() {
        return None;
    }
    let mut j = i + 1;
    while j < b.len() && b[j] != b'\n' && j - i < MAX_TEX {
        match b[j] {
            b'\\' => j += 2,
            b'`' => return None,
            b'$' => {
                let ok = !b[j - 1].is_ascii_whitespace()
                    && !b
                        .get(j + 1)
                        .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'$')
                    && !bare_cjk(&md[i + 1..j]);
                return ok.then_some(j + 1);
            }
            _ => j += 1,
        }
    }
    None
}

/// `{…}` 外面有中文（或全形標點）：是一般文字夾在兩個錢號中間
fn bare_cjk(tex: &str) -> bool {
    let mut depth = 0;
    tex.chars().any(|c| {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
        depth <= 0 && ('\u{2e80}'..='\u{ffef}').contains(&c)
    })
}

/// 引言裡跨行的 `> `、markdown 的 `\*` 跳脫拿掉，空白併成一個
fn clean(tex: &str) -> String {
    let mut out = String::with_capacity(tex.len());
    for (i, l) in tex.lines().enumerate() {
        let l = if i > 0 {
            l.trim_start_matches([' ', '\t', '>'])
        } else {
            l
        };
        for w in l.split_whitespace() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(w);
        }
    }
    // `\\*` 是換行加星號，不是跳脫的星號
    let mut res = String::with_capacity(out.len());
    let mut it = out.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('*') => res.push('*'),
                Some(n) => res.extend([c, n]),
                None => res.push(c),
            }
        } else {
            res.push(c);
        }
    }
    res
}

/// 排一條。長度、`\mathchoice`、大堆疊、當掉接得住都在 common-pad 的入口裡（手寫板同一套）
pub fn typeset(tex: &str, block: bool) -> Option<Math> {
    tex::typeset(tex, block, |list| {
        let (body, up, down) = body(list)?;
        Some(Math {
            tex: tex.into(),
            block,
            width: list.width * 1000.0,
            height: up.max(list.height * 1000.0),
            depth: down.max(list.depth * 1000.0),
            body,
        })
    })
}

/// 排好的東西畫成 SVG 標籤，基線在 y=0。KaTeX 字型沒有的字（中文）用 `<text>`，交給畫面的字型；
/// 其他沒有的字回 None（缺字的式子會看錯，寧可留原文）。
/// 後兩個值是中文字往上、往下到哪：套件不知道中文字會伸到基線下面，照它給的高度底部會被切掉
fn body(list: &DisplayList) -> Option<(String, f64, f64)> {
    let mut out = String::new();
    let (mut up, mut down) = (0.0_f64, 0.0_f64);
    let mut faces: HashMap<&str, ttf_parser::Face<'static>> = HashMap::new();
    let (px, py) = (|x: f64| x * 1000.0, |y: f64| (y - list.height) * 1000.0);
    for item in &list.items {
        match item {
            DisplayItem::GlyphPath {
                x,
                y,
                scale,
                font,
                char_code,
                color,
            } => {
                let (x, y, fill) = (px(*x), py(*y), paint("fill", color));
                let id = ratex_font::FontId::parse(font);
                let ch = id.map_or_else(
                    || char::from_u32(*char_code),
                    |id| Some(ratex_font::katex_ttf_glyph_char(id, *char_code)),
                )?;
                if !faces.contains_key(font.as_str()) {
                    if let Some(f) = face(font) {
                        faces.insert(font, f);
                    }
                }
                let glyph = faces
                    .get(font.as_str())
                    .and_then(|f| Some((f, f.glyph_index(ch)?)));
                match glyph {
                    Some((f, g)) => {
                        let mut d = Outline(String::new());
                        // 空白字沒有線條
                        if f.outline_glyph(g, &mut d).is_some() {
                            let s = scale * 1000.0 / f64::from(f.units_per_em());
                            let _ = write!(
                                out,
                                "<path transform=\"translate({x:.0} {y:.0}) scale({s:.3} {:.3})\" d=\"{}\"{fill}/>",
                                -s, d.0
                            );
                        }
                    }
                    None if ('\u{2e80}'..='\u{ffef}').contains(&ch) => {
                        let size = scale * 1000.0;
                        up = up.max(0.9 * size - y);
                        down = down.max(y + 0.2 * size);
                        let _ = write!(
                            out,
                            "<text x=\"{x:.0}\" y=\"{y:.0}\" font-family=\"{}\" font-size=\"{:.0}\"{fill}>{ch}</text>",
                            crate::wiki::FIG_FONTS,
                            size
                        );
                    }
                    None => return None,
                }
            }
            DisplayItem::Line {
                x,
                y,
                width,
                thickness,
                color,
                dashed,
            } => {
                let (x, y, w) = (px(*x), py(*y), width * 1000.0);
                // 太細的線縮小後看不到
                let t = (thickness * 1000.0).max(40.0);
                let dash = if *dashed {
                    format!(" stroke-dasharray=\"{0:.0} {0:.0}\"", t * 3.0)
                } else {
                    String::new()
                };
                let stroke = if black(color) {
                    // 線也跟著字的顏色：用長方形，不用 stroke
                    None
                } else {
                    Some(paint("stroke", color))
                };
                match (stroke, *dashed) {
                    (None, false) => {
                        let _ = write!(
                            out,
                            "<rect x=\"{x:.0}\" y=\"{:.0}\" width=\"{w:.0}\" height=\"{t:.0}\"/>",
                            y - t / 2.0
                        );
                    }
                    (s, _) => {
                        let s = s.unwrap_or_else(|| " stroke=\"currentColor\"".into());
                        let _ = write!(
                            out,
                            "<path d=\"M{x:.0} {y:.0}h{w:.0}\" stroke-width=\"{t:.0}\"{s}{dash}/>"
                        );
                    }
                }
            }
            DisplayItem::Rect {
                x,
                y,
                width,
                height,
                color,
            } => {
                let _ = write!(
                    out,
                    "<rect x=\"{:.0}\" y=\"{:.0}\" width=\"{:.0}\" height=\"{:.0}\"{}/>",
                    px(*x),
                    py(*y),
                    width * 1000.0,
                    height * 1000.0,
                    paint("fill", color)
                );
            }
            DisplayItem::Path {
                x,
                y,
                commands,
                fill,
                color,
            } => {
                let (x, y) = (px(*x), py(*y));
                let how = if *fill {
                    paint("fill", color)
                } else {
                    let c = if black(color) {
                        " stroke=\"currentColor\"".into()
                    } else {
                        paint("stroke", color)
                    };
                    format!(" fill=\"none\" stroke-width=\"40\"{c}")
                };
                // 填色的一段一段分開畫（疊在一起的不會互相挖空，同 ratex-svg）
                let mut parts: Vec<String> = Vec::new();
                for c in commands {
                    if parts.is_empty() || (*fill && matches!(c, PathCommand::MoveTo { .. })) {
                        parts.push(String::new());
                    }
                    let d = parts.last_mut()?;
                    let p = |a: f64, b: f64| format!("{:.0} {:.0}", x + a * 1000.0, y + b * 1000.0);
                    let _ = match *c {
                        PathCommand::MoveTo { x, y } => write!(d, "M{}", p(x, y)),
                        PathCommand::LineTo { x, y } => write!(d, "L{}", p(x, y)),
                        PathCommand::CubicTo {
                            x1,
                            y1,
                            x2,
                            y2,
                            x,
                            y,
                        } => write!(d, "C{} {} {}", p(x1, y1), p(x2, y2), p(x, y)),
                        PathCommand::QuadTo { x1, y1, x, y } => {
                            write!(d, "Q{} {}", p(x1, y1), p(x, y))
                        }
                        PathCommand::Close => write!(d, "Z"),
                    };
                }
                for d in parts {
                    let _ = write!(out, "<path d=\"{d}\"{how}/>");
                }
            }
        }
    }
    Some((out, up, down))
}

fn black(c: &Color) -> bool {
    c.r <= 0.0 && c.g <= 0.0 && c.b <= 0.0
}

/// 黑色（沒指定顏色）不寫，跟著整張圖的 `fill` 走
fn paint(attr: &str, c: &Color) -> String {
    if black(c) {
        return String::new();
    }
    let n = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!(" {attr}=\"#{:02x}{:02x}{:02x}\"", n(c.r), n(c.g), n(c.b))
}

/// 字形的線條，單位是字型自己的（KaTeX 一個字 1000，都是整數）
struct Outline(String);

impl ttf_parser::OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        let _ = write!(self.0, "M{x:.0} {y:.0}");
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let _ = write!(self.0, "L{x:.0} {y:.0}");
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let _ = write!(self.0, "Q{x1:.0} {y1:.0} {x:.0} {y:.0}");
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let _ = write!(self.0, "C{x1:.0} {y1:.0} {x2:.0} {y2:.0} {x:.0} {y:.0}");
    }
    fn close(&mut self) {
        self.0.push('Z');
    }
}

// ---- 簡單的式子換成 Unicode ----

/// 搜尋摘要那種切下來的一小段：換得了的換成 Unicode，沒有指令的留原文，其他的寫「…」；頭尾被切掉一半的 `$$` 也是「…」
pub fn brief(md: &str) -> String {
    let cmd =
        |s: &str| (s.as_bytes().windows(2)).any(|w| w[0] == b'\\' && w[1].is_ascii_alphabetic());
    let (mut out, mut rest) = (String::new(), md);
    // 後面接的是一般的字：這個 $$ 是收尾，前半條被切掉了
    let text = |s: &str| {
        let s = s.split('$').next().unwrap_or(s);
        bare_cjk(s) && !cmd(s)
    };
    if let Some((head, tail)) = md.split_once("$$") {
        if !head.contains(['$', '`']) && (cmd(head) || text(tail)) {
            out.push_str(if cmd(head) { "…" } else { head });
            rest = tail;
        }
    }
    let mut at = 0;
    for f in find(rest) {
        out.push_str(&rest[at..f.start]);
        let tex = clean(&rest[f.start + f.fence..f.end - f.fence]);
        // 沒有指令的（`R_F\, i`）原文就看得懂，只拿掉大括號和間距
        let raw = || (!cmd(&tex)).then(|| tex.replace("\\,", "").replace(['{', '}', '\\'], ""));
        out.push_str(
            &unicode(&tex)
                .or_else(raw)
                .map_or("…".into(), |t| escape_text(&t)),
        );
        at = f.end;
    }
    // 剩下的 $$ 沒有成對：後面是公式的前半條才拿掉，一般的字（`$$` 是行程編號）留著
    match rest[at..].split_once("$$") {
        Some((head, tail)) if !text(tail) => out + head + "…",
        _ => out + &rest[at..],
    }
}

/// 換得了才回；有分數、根號、總和、粗體、帽子、沒有上下標字的都回 None（改畫圖）
pub fn unicode(tex: &str) -> Option<String> {
    line(tex, false)
}

/// `loose`：分數、根號、沒有小字的上下標也寫成一行
fn line(tex: &str, loose: bool) -> Option<String> {
    if tex.len() > 200 {
        return None;
    }
    let mut p = Uni::new(tex, loose);
    p.run(false)?;
    p.s.is_empty()
        .then(|| p.out.trim().to_owned())
        .filter(|t| !t.is_empty())
}

struct Uni<'a> {
    s: &'a str,
    out: String,
    /// 剛放了 log 這種函數名，後面接字母要空一格
    func: bool,
    loose: bool,
    /// 乘在一起的有幾個：不只一個的當分母、根號裡的、上標時要括起來
    many: usize,
}

impl<'a> Uni<'a> {
    fn new(s: &'a str, loose: bool) -> Self {
        Uni {
            s,
            out: String::new(),
            func: false,
            loose,
            many: 0,
        }
    }

    /// 下一個 `{…}`、指令或字，寫成一行；`sum`：只有加減、關係、又是分數的才括（當分子），
    /// 不然不只一個的都括
    fn part(&mut self, sum: bool) -> Option<String> {
        self.s = self.s.trim_start();
        let mut p = Uni::new(self.s, self.loose);
        match p.next()? {
            '{' => p.run(true)?,
            '\\' => {
                let name = p.command()?;
                p.named(name)?;
            }
            c if c.is_alphanumeric() => p.atom(c.encode_utf8(&mut [0; 4])),
            _ => return None,
        }
        self.s = p.s;
        let t = p.out.trim();
        let wrap = t.contains([' ', '/']) || !sum && p.many > 1;
        (!t.is_empty()).then(|| if wrap { format!("({t})") } else { t.into() })
    }

    /// 放一個分數或根號：前後直接接著乘的東西時括起來，`(k/2)Vov²` 才不會看成 k/(2Vov²)
    fn whole(&mut self, t: &str) {
        let before = self
            .out
            .ends_with(|c: char| c.is_alphanumeric() || ")]/√".contains(c));
        if before || self.more() {
            self.atom(&format!("({t})"));
        } else {
            self.atom(t);
        }
        self.many += 1;
    }

    /// 後面（跳過空白）直接接著乘的東西，或上標
    fn more(&self) -> bool {
        let mut s = self.s.trim_start();
        while let Some(b) = ["\\,", "\\;", "\\:", "\\!", "\\ ", "~"]
            .iter()
            .find_map(|x| s.strip_prefix(x))
        {
            s = b.trim_start();
        }
        let Some(x) = s.strip_prefix('\\') else {
            return s.starts_with(|c: char| c.is_alphanumeric() || "([{^".contains(c));
        };
        let n = x.bytes().take_while(u8::is_ascii_alphabetic).count();
        let (name, rest) = x.split_at(n);
        match name {
            "left" => !rest.trim_start().starts_with(['.', ')', ']']),
            "right" | "quad" | "qquad" | "text" | "bmod" | "pmod" | "" => false,
            _ => look(RELS, name).is_none(),
        }
    }

    fn next(&mut self) -> Option<char> {
        let c = self.s.chars().next()?;
        self.s = &self.s[c.len_utf8()..];
        Some(c)
    }

    /// `\` 後面的指令名
    fn command(&mut self) -> Option<&'a str> {
        let n = self.s.bytes().take_while(u8::is_ascii_alphabetic).count();
        let n = if n == 0 {
            self.s.chars().next()?.len_utf8()
        } else {
            n
        };
        let (a, b) = self.s.split_at(n);
        self.s = if n > 1 || a.as_bytes()[0].is_ascii_alphabetic() {
            b.trim_start()
        } else {
            b
        };
        Some(a)
    }

    /// `{…}` 裡面的原文（只收沒有再包括號、沒有指令的）
    fn words(&mut self) -> Option<&'a str> {
        let (a, b) = self.s.trim_start().strip_prefix('{')?.split_once('}')?;
        self.s = b;
        (!a.contains(['{', '\\', '$'])).then_some(a)
    }

    fn atom(&mut self, t: &str) {
        let word = t.starts_with(|c: char| c.is_alphanumeric());
        if self.func && word {
            self.out.push(' ');
        }
        self.func = false;
        let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit() || c == '.');
        // 多位數、∂a、Δt、開頭的 dt 都算一個
        let one = digit(t.chars().next()) && digit(self.out.chars().last());
        if !(one || self.out.ends_with(['∂', 'Δ']) || self.out == "d") {
            self.many += 1;
        }
        self.out.push_str(t);
    }

    /// 前後空一格的（關係、二元運算）
    fn spaced(&mut self, t: &str) {
        self.func = false;
        if !self.out.is_empty() && !self.out.ends_with(' ') {
            self.out.push(' ');
        }
        self.out.push_str(t);
        self.out.push(' ');
    }

    fn function(&mut self, t: &str) {
        if self
            .out
            .ends_with(|c: char| c.is_alphanumeric() || c == ')')
        {
            self.out.push(' ');
        }
        self.out.push_str(t);
        self.func = true;
    }

    /// `+`、`-` 前面有東西才是二元的
    fn sign(&mut self, t: &str) {
        let last = self.out.chars().last();
        let binary = last.is_some_and(|c| !" ([{,|‖/".contains(c));
        if binary {
            self.spaced(t);
        } else {
            self.atom(t);
        }
    }

    fn run(&mut self, group: bool) -> Option<()> {
        while let Some(c) = self.next() {
            match c {
                '}' if group => return Some(()),
                '}' | '&' | '#' => return None,
                '{' => self.run(true)?,
                ' ' => {}
                '~' => self.out.push(' '),
                '^' | '_' => self.script(c == '^')?,
                '\'' => {
                    let more = self.s.bytes().take_while(|b| *b == b'\'').count();
                    self.s = &self.s[more..];
                    self.out.push_str(["′", "″", "‴"].get(more)?);
                }
                '=' | '<' | '>' => self.spaced(c.encode_utf8(&mut [0; 4])),
                '+' => self.sign("+"),
                '-' => self.sign("−"),
                ',' | ';' => {
                    self.atom(c.encode_utf8(&mut [0; 4]));
                    self.out.push(' ');
                }
                '\\' => {
                    let name = self.command()?;
                    self.named(name)?;
                }
                c if c.is_alphanumeric() || "()[]|/.:!?*%…≤≥≠≈×·−→∈".contains(c) =>
                {
                    self.atom(c.encode_utf8(&mut [0; 4]));
                }
                _ => return None,
            }
        }
        (!group).then_some(())
    }

    fn named(&mut self, name: &str) -> Option<()> {
        match name {
            "text" | "mathrm" | "operatorname" | "textrm" => {
                let w = self.words()?;
                if name == "text" {
                    self.out.push_str(w);
                } else if w.chars().count() > 1 {
                    self.function(w);
                } else {
                    self.atom(w);
                }
            }
            "mathbb" => {
                let w = self.words()?;
                let (_, t) = [
                    ("R", "ℝ"),
                    ("N", "ℕ"),
                    ("Z", "ℤ"),
                    ("Q", "ℚ"),
                    ("C", "ℂ"),
                    ("P", "ℙ"),
                ]
                .into_iter()
                .find(|(k, _)| *k == w)?;
                self.atom(t);
            }
            "frac" | "dfrac" | "tfrac" if self.loose => {
                let (a, b) = (self.part(true)?, self.part(false)?);
                self.whole(&format!("{a}/{b}"));
            }
            "sqrt" if self.loose => {
                let x = self.part(false)?;
                self.whole(&format!("√{x}"));
            }
            "left" | "right" | "big" | "Big" | "bigl" | "bigr" | "Bigl" | "Bigr" | "!" => {}
            "," | ":" | ";" | " " => {
                if !self.out.ends_with(' ') {
                    self.out.push(' ');
                }
            }
            "quad" | "qquad" => self.out.push('\u{2003}'),
            "bmod" => self.spaced("mod"),
            "pmod" => {
                let w = self.words()?;
                let _ = write!(self.out, " (mod {w})");
            }
            _ => {
                let has = |t: &str| t.split(' ').any(|n| n == name);
                if has(FUNCS) {
                    self.function(name);
                } else if let Some(t) = look(RELS, name) {
                    self.spaced(t);
                } else {
                    let t = look(ATOMS, name)?;
                    self.atom(t);
                }
            }
        }
        Some(())
    }

    /// 上下標：裡面每個字都要有對應的 Unicode 上下標字
    fn script(&mut self, up: bool) -> Option<()> {
        self.s = self.s.trim_start();
        let mut inner = Uni::new("", self.loose);
        let c = self.next()?;
        match c {
            '{' => {
                inner.s = self.s;
                inner.run(true)?;
                self.s = inner.s;
            }
            '\\' => {
                inner.s = self.s;
                let name = inner.command()?;
                inner.named(name)?;
                self.s = inner.s;
            }
            '}' | '^' | '_' | ' ' => return None,
            c => inner.out.push(c),
        }
        let table = if up { SUP } else { SUB };
        let has = |c| c == ' ' || table.iter().any(|(k, _)| *k == c) || up && "′″‴⋆*°†".contains(c);
        // 整個字當下標的（`V_{in}`）跟換不了的（`V_{out}`）寫法一樣
        let name = !up && inner.out.len() > 1 && inner.out.bytes().all(|c| c.is_ascii_alphabetic());
        if self.loose && (name || !inner.out.chars().all(has)) {
            let t = inner.out.trim();
            self.out += &match up {
                false => t.to_owned(),
                true if t.chars().count() > 1 => format!("^({t})"),
                true => format!("^{t}"),
            };
            return Some(());
        }
        for c in inner.out.chars().filter(|c| *c != ' ') {
            // 本來就畫在上面的
            if up && "′″‴⋆*°†".contains(c) {
                self.out.push(c);
                continue;
            }
            let (_, t) = table.iter().find(|(k, _)| *k == c)?;
            self.out.push(*t);
        }
        Some(())
    }
}

fn look(table: &'static [(&'static str, &'static str)], name: &str) -> Option<&'static str> {
    table.iter().find(|(k, _)| *k == name).map(|(_, t)| *t)
}

const FUNCS: &str = "log ln lg exp max min sup inf det dim sin cos tan arcsin arccos arctan sinh cosh tanh gcd deg ker Pr arg";

const RELS: &[(&str, &str)] = &[
    ("le", "≤"),
    ("leq", "≤"),
    ("ge", "≥"),
    ("geq", "≥"),
    ("lt", "<"),
    ("gt", ">"),
    ("ne", "≠"),
    ("neq", "≠"),
    ("approx", "≈"),
    ("equiv", "≡"),
    ("sim", "∼"),
    ("propto", "∝"),
    ("in", "∈"),
    ("notin", "∉"),
    ("subset", "⊂"),
    ("subseteq", "⊆"),
    ("supseteq", "⊇"),
    ("cup", "∪"),
    ("cap", "∩"),
    ("to", "→"),
    ("rightarrow", "→"),
    ("leftarrow", "←"),
    ("leftrightarrow", "↔"),
    ("Rightarrow", "⇒"),
    ("implies", "⇒"),
    ("iff", "⇔"),
    ("Leftrightarrow", "⇔"),
    ("mapsto", "↦"),
    ("mid", "|"),
    ("times", "×"),
    ("cdot", "·"),
    ("div", "÷"),
    ("pm", "±"),
    ("wedge", "∧"),
    ("land", "∧"),
    ("vee", "∨"),
    ("lor", "∨"),
    ("oplus", "⊕"),
    ("otimes", "⊗"),
    ("perp", "⊥"),
];

const ATOMS: &[(&str, &str)] = &[
    ("alpha", "α"),
    ("beta", "β"),
    ("gamma", "γ"),
    ("delta", "δ"),
    ("epsilon", "ϵ"),
    ("varepsilon", "ε"),
    ("zeta", "ζ"),
    ("eta", "η"),
    ("theta", "θ"),
    ("iota", "ι"),
    ("kappa", "κ"),
    ("lambda", "λ"),
    ("mu", "μ"),
    ("nu", "ν"),
    ("xi", "ξ"),
    ("pi", "π"),
    ("rho", "ρ"),
    ("sigma", "σ"),
    ("tau", "τ"),
    ("phi", "ϕ"),
    ("varphi", "φ"),
    ("chi", "χ"),
    ("psi", "ψ"),
    ("omega", "ω"),
    ("Gamma", "Γ"),
    ("Delta", "Δ"),
    ("Theta", "Θ"),
    ("Lambda", "Λ"),
    ("Xi", "Ξ"),
    ("Pi", "Π"),
    ("Sigma", "Σ"),
    ("Phi", "Φ"),
    ("Psi", "Ψ"),
    ("Omega", "Ω"),
    ("infty", "∞"),
    ("partial", "∂"),
    ("nabla", "∇"),
    ("forall", "∀"),
    ("exists", "∃"),
    ("neg", "¬"),
    ("emptyset", "∅"),
    ("ell", "ℓ"),
    ("star", "⋆"),
    ("ast", "*"),
    ("top", "T"),
    ("circ", "°"),
    ("prime", "′"),
    ("dagger", "†"),
    ("dots", "…"),
    ("ldots", "…"),
    ("cdots", "⋯"),
    ("langle", "⟨"),
    ("rangle", "⟩"),
    ("lvert", "|"),
    ("rvert", "|"),
    ("lVert", "‖"),
    ("rVert", "‖"),
    ("Vert", "‖"),
    ("|", "‖"),
    ("{", "{"),
    ("}", "}"),
    ("%", "%"),
    ("$", "$"),
    ("#", "#"),
    ("&", "&"),
    ("_", "_"),
];

const SUP: &[(char, char)] = &[
    ('0', '⁰'),
    ('1', '¹'),
    ('2', '²'),
    ('3', '³'),
    ('4', '⁴'),
    ('5', '⁵'),
    ('6', '⁶'),
    ('7', '⁷'),
    ('8', '⁸'),
    ('9', '⁹'),
    ('+', '⁺'),
    ('−', '⁻'),
    ('=', '⁼'),
    ('(', '⁽'),
    (')', '⁾'),
    ('i', 'ⁱ'),
    ('j', 'ʲ'),
    ('k', 'ᵏ'),
    ('m', 'ᵐ'),
    ('n', 'ⁿ'),
    ('p', 'ᵖ'),
    ('r', 'ʳ'),
    ('t', 'ᵗ'),
    ('x', 'ˣ'),
    ('T', 'ᵀ'),
];

const SUB: &[(char, char)] = &[
    ('0', '₀'),
    ('1', '₁'),
    ('2', '₂'),
    ('3', '₃'),
    ('4', '₄'),
    ('5', '₅'),
    ('6', '₆'),
    ('7', '₇'),
    ('8', '₈'),
    ('9', '₉'),
    ('+', '₊'),
    ('−', '₋'),
    ('=', '₌'),
    ('(', '₍'),
    (')', '₎'),
    ('a', 'ₐ'),
    ('e', 'ₑ'),
    ('i', 'ᵢ'),
    ('j', 'ⱼ'),
    ('k', 'ₖ'),
    ('m', 'ₘ'),
    ('n', 'ₙ'),
    ('p', 'ₚ'),
    ('t', 'ₜ'),
    ('x', 'ₓ'),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn swap(md: &str) -> (String, Vec<Math>) {
        let mut m = Maths::default();
        (m.replace(md), m.list)
    }

    #[test]
    fn a_lesson_line_keeps_its_words_and_typesets_the_formulas() {
        let s = "厚度 $\\propto\\sqrt{\\phi+V_R}$，*不是* 1. 清單 # 100 $20";
        let (md, maths) = plain(s).unwrap();
        assert_eq!(maths.len(), 1);
        assert!(
            md.starts_with("厚度 ![") && md.contains("(nook-math:0)"),
            "{md}"
        );
        // 公式以外照原樣：記號都跳脫了
        assert!(md.ends_with("，\\*不是\\* 1\\. 清單 \\# 100 \\$20"), "{md}");
        // 行首的空白不變成程式碼、也不被吃掉；結尾的換行不多出一個「\\」
        for (s, want) in [
            (
                "    四格 $x$",
                "\u{a0}\u{a0}\u{a0}\u{a0}四格 ![x](nook-math:0)",
            ),
            (
                "\t$x$ 結尾\n",
                "\u{a0}\u{a0}\u{a0}\u{a0}![x](nook-math:0) 結尾",
            ),
            ("$x$\n  兩格", "![x](nook-math:0)\\\n\u{a0}\u{a0}兩格"),
        ] {
            assert_eq!(plain(s).unwrap().0, want);
        }
        // 沒有公式的照一般字，錢號、系統任務不算
        for s in [
            "一般的字",
            "一顆 $20，兩顆 $40",
            "用 $display 印，$finish 停",
        ] {
            assert_eq!(bits(s), None, "{s}");
            assert_eq!(flat(s), s);
        }
        // 排不出來的留原文
        let (md, maths) = plain(r"看 $\nosuch{x}$").unwrap();
        assert!(maths.is_empty() && md.contains("nosuch"), "{md}");
        assert_eq!(
            flat(r"摻了 $10^{17}$ 個，$\frac{1}{2}$"),
            "摻了 10¹⁷ 個，1/2"
        );
        // 分數、根號、沒有小字的下標也看得出是什麼，不要變成「…」：晶片課「汲極電壓超過 Vov」
        assert_eq!(
            flat(r"電壓超過 $V_{ov}$，$V_{out}/V_{in}$"),
            "電壓超過 Vov，Vout/Vin"
        );
        for (tex, want) in [
            (r"$\frac{\partial L}{\partial a}$ 是多少", "∂L/∂a 是多少"),
            (r"$\dfrac{1}{2\pi RC}$", "1/(2πRC)"),
            (r"$\sqrt{\phi + V_R}$", "√(ϕ + VR)"),
            (r"$\frac{x - 1}{n}$", "(x − 1)/n"),
            (r"$2^{\text{指數} - 1}$", "2^(指數 − 1)"),
            (r"$x^2$、$n_i$", "x²、nᵢ"),
            (r"$\sum_{i=1}^{n} x_i$", "…"),
            // 前後直接接著乘的括起來，不然會讀成另一個式子
            (r"$I = \dfrac{k}{2}V_{ov}^2$", "I = (k/2)Vov²"),
            (r"$\tfrac{1}{2} E_{max} W$", "(1/2)EmaxW"),
            (r"$\frac{1}{2}(1+\cos \pi s)$", "(1/2)(1 + cos πs)"),
            (r"$\frac{1}{2}x\left(1 + y\right)$", "(1/2)x(1 + y)"),
            (r"$\frac{1}{2}\left(1 + y\right)$", "(1/2)(1 + y)"),
            (
                r"$\sqrt{\frac{2\varepsilon}{q}\left(\frac{1}{N_A}+\frac{1}{N_D}\right)V}$",
                "√((2ε/q)(1/NA + 1/ND)V)",
            ),
            (r"$\sqrt{x}y$、$\sqrt{xy}$", "(√x)y、√(xy)"),
            (r"$a/\frac{b}{c}$", "a/(b/c)"),
            (r"$x^{\frac{1}{2}}$", "x^(1/2)"),
            (r"$\frac{1}{R_1} + \frac{1}{R_2}$", "1/R₁ + 1/R₂"),
            (r"$\frac{a}{b} \cdot c$", "a/b · c"),
            (
                r"$C\,\frac{dv}{dt}$、$\frac{\Delta v}{\Delta t}$",
                "C dv/dt、Δv/Δt",
            ),
            (r"$\frac{1}{2a}$、$\frac{1}{10}$", "1/(2a)、1/10"),
        ] {
            assert_eq!(flat(tex), want, "{tex}");
        }
    }

    #[test]
    fn 簡單的換成_unicode() {
        for (tex, want) in [
            (r"A^{T}A\,x = A^{T}b", "AᵀA x = Aᵀb"),
            (r"A^\top x\le b", "Aᵀx ≤ b"),
            (r"x_1^2/x_2", "x₁²/x₂"),
            (r"f''(x)>0", "f″(x) > 0"),
            (r"p^\star=-\infty", "p⋆ = −∞"),
            (r"f^*(y)", "f*(y)"),
            (r"i=0,\dots,m", "i = 0, …, m"),
            (r"O(n\log n)", "O(n log n)"),
            (r"\log_2 n", "log₂ n"),
            (r"a-b+(-c)", "a − b + (−c)"),
            (r"\{u\mid u\le1\}", "{u | u ≤ 1}"),
            (r"x\in\mathbb{R}^n", "x ∈ ℝⁿ"),
            (r"10^{-6}", "10⁻⁶"),
            (r"\|x\|_2", "‖x‖₂"),
            (r"\text{勝率}=60\%", "勝率 = 60%"),
        ] {
            assert_eq!(unicode(tex).as_deref(), Some(want), "{tex}");
        }
        // 畫成圖才看得懂的
        for tex in [
            r"\frac12",
            r"\sqrt x",
            r"\hat{y}",
            r"\sum_i x_i",
            r"\mathbf{R}^n",
            r"x_{i,j}",
            r"e^{-\lambda}",
            "x^",
            "{x",
            "x}",
            "",
        ] {
            assert_eq!(unicode(tex), None, "{tex}");
        }
    }

    #[test]
    fn 句子裡的照用_自成一段的畫圖() {
        let (md, m) = swap(r"3. 移項得 $$A^{T}A\,x = A^{T}b$$，這叫**正規**");
        assert_eq!(md, "3. 移項得 AᵀA x = Aᵀb，這叫**正規**");
        assert!(m.is_empty());
        let (md, m) = swap("所以\n$$\\frac{a}{b}$$\n其中 $\\hat y$ 是");
        assert_eq!(
            md,
            "所以\n\n![\\\\frac{a}{b}](nook-math:0)\n\n其中 ![\\\\hat y](nook-math:1) 是"
        );
        assert!(m[0].block && !m[1].block);
        // 跨行、清單、引言裡的
        let (md, m) = swap("- $$x^2$$\n\n> $$\n> a+\n> b\n> $$\n");
        assert_eq!(md, "- ![x^2](nook-math:0)\n\n> ![a+ b](nook-math:1)\n");
        assert!(m.iter().all(|m| m.block));
        // 同一條只排一次
        let (md, m) = swap(r"$\hat x$、$\hat x$");
        assert_eq!((md.matches("nook-math:0").count(), m.len()), (2, 1));
    }

    #[test]
    fn 錢號_程式碼_連結不動() {
        for md in [
            "漲到 $20 和 $30",
            "US$5、HK$6",
            "$6B 8 小時、$7B",
            "`$x$` 和 ``a`$y$``",
            r"寫成 \$x\$",
            "[[a$x$|b]]",
            "[表](https://a.b/q?$x$=1)、https://a.b/$y$/c",
            "$ x $",
            "$HOME/$PATH",
            "$$沒收尾\n\n下一段$$",
            "$$",
            r"$\badcommand{x}$",
        ] {
            assert_eq!(swap(md).0, md, "{md}");
        }
    }

    #[test]
    fn 表格裡的直線不斷格() {
        let (md, _) = swap(r"| $P(A\mid B)$ | $\hat{P}\|x\|$ |");
        assert_eq!(
            md,
            r"| P(A \| B) | ![\\hat{P}\\Vert x\\Vert ](nook-math:0) |"
        );
        assert_eq!(
            each_alt(&md, |a| format!("${}$", unescape(a))),
            r"| P(A \| B) | $\hat{P}\Vert x\Vert $ |"
        );
    }

    #[test]
    fn 畫出來的過得了白名單() {
        let (_, m) = swap(
            r"$$\text{安全邊際率}=\sqrt{\frac{\alpha}{2}}\sum_{i=1}^n x_i\begin{pmatrix}1&2\\3&4\end{pmatrix}\textcolor{red}{y}$$",
        );
        let m = &m[0];
        for svg in [m.svg_em(), m.svg_px(16.0, "#eeeeee")] {
            assert!(crate::wiki::safe_svg(&svg), "{svg}");
            // 中文用文字、指定的顏色照畫、其他跟著整張圖
            assert!(svg.contains(">安</text>") && svg.contains("fill=\"#ff0000\""));
            assert!(!svg.contains("#000000") && !svg.contains("NaN"));
        }
        assert!(m.svg_px(16.0, "#eeeeee").contains(" fill=\"#eeeeee\""));
    }

    #[test]
    fn 分母的中文底部不切掉() {
        let depth = |tex: &str| swap(tex).1[0].depth;
        // 中文字伸到基線下面，分母是中文的要比分母是 1 的深
        assert!(depth(r"$$\frac{1}{\text{額}}$$") > depth(r"$$\frac{1}{1}$$") + 150.0);
    }

    #[test]
    fn 疊很多層的不會當掉() {
        for tex in [
            "{".repeat(4000),
            r"\sqrt".repeat(800),
            "x^{".repeat(1000) + &"}".repeat(1000),
            r"\frac{".repeat(400) + "1" + &"}{2}".repeat(400),
            r"\left(".repeat(300) + &r"\right)".repeat(300),
            r"\def\a{\a\a}\a".into(),
            r"\mathchoice{x}{x}{x}{x}".into(),
        ] {
            // 背景執行緒的堆疊只有 512 KB（macOS）
            let t = Instant::now();
            std::thread::Builder::new()
                .stack_size(512 * 1024)
                .spawn(move || swap(&format!("$${tex}$$")))
                .unwrap()
                .join()
                .unwrap();
            assert!(t.elapsed().as_secs() < 5);
        }
        // 很多沒收尾的不會越掃越久
        for s in ["$a ", "$$a ", "`a ", "[[a "] {
            let t = Instant::now();
            swap(&s.repeat(100_000));
            assert!(t.elapsed().as_secs() < 5, "{s}");
        }
    }

    #[test]
    fn answers_show_formulas_and_keep_the_sentence() {
        let md = "都記成 $n_i$。公式 $$n_i = B T^{3/2} e^{-E_g/2kT}$$ 裡，$E_g$ 是門檻。要 NT$20。";
        let a = Answer::new(md, false);
        assert_eq!(a.maths.len(), 3);
        assert!(!a.md.contains("$n_i") && a.md.contains("NT$20"), "{}", a.md);
        let find = |s: &str, w: &str| s.find(w).unwrap();
        // 念到公式那句：從「公式」標到句點；前一句、最後一句也對得上
        let z = find(md, "門檻。") + "門檻。".len();
        let got = &a.md[a.at(find(md, "公式")..z)];
        assert!(
            got.starts_with("公式 ![") && got.ends_with("門檻。"),
            "{got}"
        );
        assert_eq!(
            &a.md[a.at(0..find(md, "公式"))],
            "都記成 ![n\\_i](nook-math:0)。"
        );
        assert_eq!(&a.md[a.at(z..md.len())], "要 NT$20。");
        // 句子切在公式中間（公式裡有句點）：整條都算
        let cut = find(md, "B T");
        assert!(a.md[a.at(cut..z)].starts_with("!["));
        assert_eq!(a.at(0..0), 0..0);
    }

    /// 一個字一個字長出來：看不到半截的 LaTeX，錢、一般的字照出
    #[test]
    fn a_half_written_formula_waits() {
        let md = "能隙 $E_g$ 在 $$e^{-E_g/2kT}$$ 的指數上，換成 $\\frac{a}{b}$。每月 $20 美元";
        for (i, _) in md.char_indices().chain([(md.len(), ' ')]) {
            let a = Answer::new(&md[..i], true);
            let seen = each_alt(&a.md, |_| String::new());
            assert!(!seen.contains(['^', '_', '\\', '{']), "{seen}");
            let n = a.moved.len();
            assert!(n <= 3);
        }
        assert!(Answer::new(md, true).md.ends_with("$20 美元"));
        assert!(
            Answer::new("差 $x 就", true).md.ends_with("$x 就"),
            "中文出來就不是公式"
        );
        assert_eq!(
            Answer::new("寫壞的 $x", false).md,
            "寫壞的 $x",
            "寫完了照原文"
        );
        assert_eq!(Answer::new("用 `$dump` 存", true).md, "用 `$dump` 存");
        assert_eq!(Answer::new("一段\n\n$$\nx^2", true).md, "一段\n\n");
    }

    /// `$$` 還沒收尾、後面又有完整的 `$x$`：每長一個字都排得出來，寫完了那幾條都在
    #[test]
    fn an_open_block_with_formulas_after_it_grows_safely() {
        for (md, n) in [
            ("溫度 $$n_i 裡，$E_g$", 1),
            ("美元寫成 $$ 也行，$E_g$ 是門檻。", 1),
            ("公式 $$n = \\text{若 $x$ 大}$", 1),
            ("$$\nn_i = B\n其中 $E_g$ 是", 1),
            ("$a$ 和 $$b $c$ 再 $d$", 3),
        ] {
            for (i, _) in md.char_indices().chain([(md.len(), ' ')]) {
                let a = Answer::new(&md[..i], true);
                assert!(a.at(0..i).end <= a.md.len(), "{}", &md[..i]);
            }
            assert_eq!(Answer::new(md, false).maths.len(), n, "{md}");
        }
    }
}
