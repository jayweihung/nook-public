//! 頁首的 `---` 那塊：只認本機 Wiki 用得到的幾個鍵（title、tags、updated、source_refs），其他略過。
//! 不是完整的 YAML；認不出來的當沒寫，不會整頁打不開。

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Front {
    pub title: String,
    pub tags: Vec<String>,
    pub updated: String,
    /// 這頁是照哪些檔寫的
    pub refs: Vec<Ref>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ref {
    pub path: String,
    pub lines: String,
    pub commit: String,
    /// 文件的頁碼
    pub pages: String,
    /// 網頁存下來的：原本的網址、哪天存的
    pub url: String,
    pub saved: String,
}

impl Ref {
    /// `src/eval.c:120-188 @1a2b3c4`、`手冊.pdf 第 12 頁`
    pub fn label(&self) -> String {
        let mut s = self.path.clone();
        if !self.lines.is_empty() {
            s = format!("{s}:{}", self.lines);
        }
        if !self.pages.is_empty() {
            s = format!("{s} 第 {} 頁", self.pages);
        }
        if !self.commit.is_empty() {
            s = format!("{s} @{}", self.commit);
        }
        if !self.saved.is_empty() {
            s = format!("{s}，{} 存的", self.saved);
        }
        s
    }
}

/// 整個檔 → 頁首和內文；換行先收成 `\n`。沒有頁首就整個是內文
pub fn split(text: &str) -> (Front, &str) {
    let Some(rest) = text.strip_prefix("---\n") else {
        return (Front::default(), text);
    };
    let mut at = 0;
    for line in rest.split_inclusive('\n') {
        if matches!(line.trim_end(), "---" | "...") {
            return (parse(&rest[..at]), &rest[at + line.len()..]);
        }
        at += line.len();
    }
    (Front::default(), text)
}

fn parse(s: &str) -> Front {
    let mut f = Front::default();
    let mut key = String::new();
    for line in s.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        if !line.starts_with([' ', '\t', '-']) {
            let Some((k, v)) = line.split_once(':') else {
                key.clear();
                continue;
            };
            key = k.trim().to_owned();
            let v = v.trim();
            match key.as_str() {
                "title" => f.title = unquote(v),
                "updated" => f.updated = unquote(v),
                "tags" | "tag" => f.tags.extend(list(v)),
                _ => {}
            }
            continue;
        }
        let l = line.trim();
        let (item, l) = match l.strip_prefix('-') {
            Some(r) => (true, r.trim()),
            None => (false, l),
        };
        match key.as_str() {
            "tags" | "tag" if item => f.tags.extend(list(l)),
            "source_refs" => {
                if item {
                    f.refs.push(Ref::default());
                }
                let Some(r) = f.refs.last_mut() else { continue };
                match l
                    .split_once(": ")
                    .or_else(|| Some((l.strip_suffix(':')?, "")))
                {
                    Some(("path", v)) => r.path = unquote(v),
                    Some(("lines", v)) => r.lines = unquote(v),
                    Some(("commit", v)) => r.commit = unquote(v),
                    Some(("pages" | "page", v)) => r.pages = unquote(v),
                    Some(("url", v)) => r.url = unquote(v),
                    Some(("saved", v)) => r.saved = unquote(v),
                    // 只寫一個路徑的（`- src/eval.c`）
                    None if item => r.path = unquote(l),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    f.refs.retain(|r| !r.path.is_empty());
    let mut seen: Vec<String> = Vec::new();
    f.tags.retain(|t| {
        let new = !seen.contains(t);
        seen.push(t.clone());
        new
    });
    f
}

/// `[a, b]`、`a, b`、`a`
fn list(v: &str) -> Vec<String> {
    let v = v.trim();
    let v = v
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .unwrap_or(v);
    v.split(',')
        .map(|t| unquote(t).trim_start_matches('#').trim().to_owned())
        .filter(|t| !t.is_empty())
        .collect()
}

fn unquote(v: &str) -> String {
    let v = v.trim();
    for q in ['"', '\''] {
        if let Some(i) = v.strip_prefix(q).and_then(|v| v.strip_suffix(q)) {
            return i.to_owned();
        }
    }
    v.to_owned()
}
