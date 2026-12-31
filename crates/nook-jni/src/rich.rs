//! Natasha 的回答（markdown）切成幾塊純文字給 Kotlin 畫：不經過 HTML，Kotlin 只照位置套字型。
//! 寫到一半的（**、``` 還沒收）照 markdown 的規則：記號先照原文，程式碼先當程式碼。

use markdown::{mdast::Node, to_mdast, ParseOptions};
use nook_core::lesson::{runs, RunKind};
use nook_core::math::{bits, Answer, Bit, Math, MATH_URL};
use nook_core::spot::{opens, Source};
use serde_json::{json, Value};

use crate::{call, string, text};
use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jbyteArray, jfloat, jint, jstring};
use jni::JNIEnv;
use resvg::{tiny_skia, usvg};

/// 一塊字：內容和 `[開始, 結束, 種類(, 網址)]`，位置是 UTF-16（Java 的 String）
#[derive(Default)]
struct Run {
    text: String,
    len: usize,
    spans: Vec<Value>,
}

impl Run {
    fn push(&mut self, s: &str) {
        self.text.push_str(s);
        self.len += s.encode_utf16().count();
    }

    fn json(self) -> Value {
        json!({ "text": self.text, "spans": self.spans })
    }
}

/// 上課的字（不是 markdown）：下標、上標標成 "sub"、"sup"，切法在 nook_core::lesson::runs
pub(crate) fn script(text: &str) -> Value {
    let mut run = Run::default();
    for r in runs(text) {
        let a = run.len;
        run.push(&r.t);
        match r.kind {
            RunKind::Text => {}
            RunKind::Sub => run.spans.push(json!([a, run.len, "sub"])),
            RunKind::Sup => run.spans.push(json!([a, run.len, "sup"])),
        }
    }
    run.json()
}

/// 課文（不是 markdown，#1498）：`$…$` 標成 "m"，同回答裡的公式
pub(crate) fn said(text: &str) -> Value {
    let mut run = Run::default();
    for b in bits(text).unwrap_or_else(|| vec![Bit::Text(text.into())]) {
        match b {
            Bit::Text(t) => run.push(&t),
            Bit::Tex(tex) => {
                let a = run.len;
                run.push(&format!("${tex}$"));
                run.spans.push(json!([a, run.len, "m", 0, tex]));
            }
        }
    }
    let mut v = run.json();
    // 念給看不見的人聽的：公式寫成一行，不念原始碼
    v["say"] = nook_core::math::flat(text).into();
    v
}

/// 同 [`script`]，再把老師正在講的那句（`text` 的位元組範圍）標成 "said"（#762，像影音逐字稿的目前那句）
pub(crate) fn script_said(text: &str, said: std::ops::Range<usize>) -> Value {
    let mut v = script(text);
    // 上下標記號會被拿掉：前面那段照同一套切完再數長度，位置才對得上畫出來的字
    let at = |i: usize| {
        text.get(..i).map(|t| {
            script(t)["text"]
                .as_str()
                .unwrap_or("")
                .encode_utf16()
                .count()
        })
    };
    if let (Some(a), Some(z), Some(spans)) =
        (at(said.start), at(said.end), v["spans"].as_array_mut())
    {
        if a < z {
            spans.push(json!([a, z, "said"]));
        }
    }
    v
}

/// 內文裡圖的網址是第幾條公式；不是公式給一個不會有的
fn math_no(url: &str) -> usize {
    (url.strip_prefix(MATH_URL).and_then(|n| n.parse().ok())).unwrap_or(usize::MAX)
}

struct Doc<'a> {
    maths: &'a [Math],
    md: &'a str,
    /// 正在念的那句在 `md` 的哪裡（byte）：畫出來的字標成 "said"
    said: std::ops::Range<usize>,
    /// 出處：外面的網址只有這些做成連結，其他是一般字
    sources: &'a [Source],
    out: Vec<Value>,
    run: Run,
}

/// `[{"text","spans":[[a,b,"b"|"i"|"s"|"c"|"q"|"h1"…"h6"|"a"(,網址)]]} | {"code"} | {"table":[[{"text","spans"}]]}]`，表格第一列是欄名。
/// 公式是一段 LaTeX 原文標成 "m"，後面帶 1＝自成一行（圖跟 [`formula`] 拿）。
/// `said`：正在念的那句（`md` 的 byte 範圍），另外標成 "said"；沒有給空的範圍。`live`：還在寫，寫到一半的公式先不出來
pub fn blocks(md: &str, said: std::ops::Range<usize>, sources: &[Source], live: bool) -> Value {
    let answer = Answer::new(md, live);
    let (md, said) = nook_core::bold::bold_said(&answer.md, answer.at(said));
    let md = md.as_str();
    let mut d = Doc {
        maths: &answer.maths,
        md,
        said,
        sources,
        out: Vec::new(),
        run: Run::default(),
    };
    match to_mdast(md, &ParseOptions::gfm()) {
        Ok(Node::Root(r)) => d.blocks(&r.children, "\n\n", true),
        _ => d.run.push(md), // gfm 不會出錯；真的錯了照原文
    }
    d.flush();
    Value::Array(d.out)
}

impl Doc<'_> {
    fn flush(&mut self) {
        let run = std::mem::take(&mut self.run);
        if !run.text.is_empty() {
            self.out.push(run.json());
        }
    }

    /// 裡面的字套上這種樣式
    fn mark(&mut self, kind: &str, url: Option<&str>, f: impl FnOnce(&mut Self)) {
        let a = self.run.len;
        f(self);
        let b = self.run.len;
        if b > a {
            self.run.spans.push(match url {
                Some(u) => json!([a, b, kind, u]),
                None => json!([a, b, kind]),
            });
        }
    }

    /// 放進 `n` 的字 `s`，落在正在念的那句裡的標成 "said"
    fn put(&mut self, n: &Node, s: &str) {
        let a = self.run.len;
        self.run.push(s);
        let Some(p) = n.position() else { return };
        let from = self.said.start.max(p.start.offset);
        let to = self.said.end.min(p.end.offset);
        if from >= to {
            return;
        }
        // 跳脫、換行縮排會讓畫出來的字比原文短：照那段字去找，找不到就整塊標
        let raw = self.md.get(from..to).unwrap_or("");
        let at = match s.get(from - p.start.offset..to - p.start.offset) {
            Some(t) if t == raw => Some(from - p.start.offset),
            _ => s.find(raw).filter(|_| !raw.is_empty()),
        };
        let r = at.map_or(0..s.len(), |i| i..i + raw.len());
        let u = |i: usize| a + s[..i].encode_utf16().count();
        self.run.spans.push(json!([u(r.start), u(r.end), "said"]));
    }

    /// 沒特別處理的（HTML、註腳、連結定義）：照原文，不漏字
    fn raw(&mut self, n: &Node) {
        if let Some(p) = n.position() {
            self.put(n, &self.md[p.start.offset..p.end.offset]);
        }
    }

    /// top：最外層。清單、引用裡的程式碼和表格不另開一塊，寫成等寬字
    fn blocks(&mut self, ns: &[Node], gap: &str, top: bool) {
        for (i, n) in ns.iter().enumerate() {
            if i > 0 && !self.run.text.is_empty() {
                // 標題跟它下面那段靠近一點
                let after_head = matches!(ns[i - 1], Node::Heading(_));
                self.run.push(if after_head { "\n" } else { gap });
            }
            match n {
                Node::Paragraph(p) => self.inline(&p.children),
                Node::Heading(h) => {
                    self.mark(&format!("h{}", h.depth), None, |d| d.inline(&h.children))
                }
                Node::List(l) => {
                    for (k, item) in l.children.iter().enumerate() {
                        if k > 0 {
                            self.run.push("\n");
                        }
                        self.run.push(&match l.start {
                            Some(s) => format!("{}. ", s as usize + k),
                            None => "• ".into(),
                        });
                        let at = self.run.text.len();
                        self.blocks(item.children().map_or(&[], Vec::as_slice), "\n", false);
                        self.indent(at);
                    }
                }
                Node::Blockquote(q) => self.mark("q", None, |d| d.blocks(&q.children, "\n", false)),
                Node::ThematicBreak(_) => self.run.push("———"),
                Node::Code(c) if top => {
                    self.run.text.truncate(self.run.text.trim_end().len());
                    self.flush();
                    self.out.push(json!({ "code": c.value }));
                }
                Node::Code(c) => self.mark("c", None, |d| d.run.push(&c.value)),
                Node::Table(t) if top => {
                    self.run.text.truncate(self.run.text.trim_end().len());
                    self.flush();
                    let rows: Vec<Value> = t
                        .children
                        .iter()
                        .map(|r| {
                            let cells = r.children().map_or(&[][..], Vec::as_slice);
                            cells
                                .iter()
                                .map(|c| {
                                    self.inline(c.children().map_or(&[], Vec::as_slice));
                                    std::mem::take(&mut self.run).json()
                                })
                                .collect()
                        })
                        .collect();
                    self.out.push(json!({ "table": rows }));
                }
                Node::Table(_) => self.mark("c", None, |d| d.raw(n)),
                _ => self.raw(n),
            }
        }
    }

    /// 清單這一項第二行起往右縮一格（`at` 是這項開始的 byte）；樣式的位置跟著移
    fn indent(&mut self, at: usize) {
        let tail = self.run.text.split_off(at);
        let base = self.run.text.encode_utf16().count();
        // 每個換行後面多一個全形空白（UTF-16 一格）
        let breaks: Vec<usize> = tail
            .encode_utf16()
            .enumerate()
            .filter(|(_, c)| *c == u16::from(b'\n'))
            .map(|(i, _)| base + i + 1)
            .collect();
        let shift = |v: &mut Value| {
            let p = v.as_u64().unwrap_or(0) as usize;
            *v = json!(p + breaks.iter().filter(|b| **b <= p).count());
        };
        for s in self.run.spans.iter_mut().filter_map(Value::as_array_mut) {
            if s[1].as_u64().unwrap_or(0) as usize > base {
                shift(&mut s[0]);
                shift(&mut s[1]);
            }
        }
        self.run.text.push_str(&tail.replace('\n', "\n　"));
        self.run.len += breaks.len();
    }

    fn inline(&mut self, ns: &[Node]) {
        for n in ns {
            match n {
                Node::Text(t) => self.put(n, &t.value),
                Node::Strong(x) => self.mark("b", None, |d| d.inline(&x.children)),
                Node::Emphasis(x) => self.mark("i", None, |d| d.inline(&x.children)),
                Node::Delete(x) => self.mark("s", None, |d| d.inline(&x.children)),
                Node::InlineCode(c) => self.mark("c", None, |d| d.put(n, &c.value)),
                Node::Link(l) if opens(&l.url, self.sources) => {
                    self.mark("a", Some(&l.url), |d| d.inline(&l.children))
                }
                Node::Link(l) => self.inline(&l.children),
                Node::Image(i) => match self.maths.get(math_no(&i.url)) {
                    Some(m) => {
                        let a = self.run.len;
                        self.put(n, &format!("${}$", m.tex));
                        let tex = &m.tex;
                        let own = u8::from(m.block);
                        self.run.spans.push(json!([a, self.run.len, "m", own, tex]));
                    }
                    None => self.run.push(&i.alt),
                },
                Node::Break(_) => self.run.push("\n"),
                _ => self.raw(n),
            }
        }
    }
}

/// 一條公式畫成圖（[`blocks`] 的 "m"）：`em` 內文字級幾像素、`color` 0xRRGGBB。
/// 前 4 個 byte 是基線以下幾像素（big-endian），後面是 PNG；畫不出來是 None，Kotlin 就留 LaTeX 原文
fn formula(tex: &str, own: bool, em: f32, color: u32) -> Option<Vec<u8>> {
    let (svg, w, h, down) =
        nook_core::math::typeset(tex, own)?.svg_line(em, &format!("#{color:06x}"));
    // 數學字形都是線條；`\text{}` 裡的中文是 <text>，要有系統字型才畫得出來。一條最長 4 KB，寬的也留得下
    let mut opt = usvg::Options::default();
    if svg.contains("<text") {
        opt.fontdb = crate::lesson::fonts();
    }
    let tree = usvg::Tree::from_str(&svg, &opt).ok()?;
    let px = |x: f32| (x.ceil() as u32).clamp(1, 8192);
    let mut map = tiny_skia::Pixmap::new(px(w), px(h))?;
    resvg::render(&tree, tiny_skia::Transform::identity(), &mut map.as_mut());
    let mut out = (down.round() as i32).to_be_bytes().to_vec();
    out.extend(map.encode_png().ok()?);
    Some(out)
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_formulaPng<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    tex: JString<'l>,
    own: jboolean,
    em: jfloat,
    color: jint,
) -> jbyteArray {
    crate::guard(&mut env, std::ptr::null_mut(), |env| {
        let tex = string(env, &tex)?;
        Ok(
            match formula(&tex, own != 0, em, color as u32 & 0xff_ffff) {
                Some(b) => env.byte_array_from_slice(&b)?.into_raw(),
                None => std::ptr::null_mut(),
            },
        )
    })
}

/// Natasha 的連結點回哪裡（[`nook_core::spot`]）：`{"book":id,"kind","from"}`（from 是劃線那種位置字串，給 openBook）、
/// `{"media":id,"ms"}`、`{"design","file","line","time","sig"}`；不認得是 `{}`。沒寫位置的欄位是 null
fn spot_json(url: &str) -> Value {
    use nook_core::reader::At;
    use nook_core::spot::{parse, InChip, Spot};
    use nook_core::wave::Point;
    match parse(url) {
        Some(Spot::Wiki(slug)) => json!({ "wiki": slug }),
        Some(Spot::Book { id, at, quote }) => {
            use nook_core::reader::quote_from;
            let (kind, from) = match at {
                Some(At::Page(p)) if quote.is_some() => {
                    (Some("pdf"), quote.map(|q| quote_from(&q, Some(p))))
                }
                Some(At::Page(p)) => (Some("pdf"), Some(p.to_string())),
                Some(At::Cfi(c)) => (Some("epub"), Some(c)),
                // 原句：書是哪種格式都能找，照書架上的格式開
                None => (None, quote.map(|q| quote_from(&q, None))),
            };
            json!({ "book": id, "kind": kind, "from": from })
        }
        Some(Spot::Media { id, ms }) => json!({ "media": id, "ms": ms.unwrap_or(-1) }),
        Some(Spot::Chip { design, file, at }) => {
            let (line, wave) = match at {
                Some(InChip::Line(l)) => (l, Point::default()),
                Some(InChip::Wave(p)) => (0, p),
                None => (0, Point::default()),
            };
            json!({ "design": design, "file": file, "line": line, "time": wave.time, "sig": wave.sig })
        }
        None => json!({}),
    }
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_spot<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    url: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(spot_json(&string(env, &url)?))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaRich<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    md: JString<'l>,
    from: jint,
    to: jint,
    sources: JString<'l>,
    live: jboolean,
) -> jstring {
    call(env, |env| {
        let md = string(env, &md)?;
        // 讀不懂就當沒有出處：外面的網址都不做成連結
        let sources: Vec<Source> =
            serde_json::from_str(&string(env, &sources)?).unwrap_or_default();
        let said = from.max(0) as usize..to.max(0) as usize;
        Ok(text(
            json!({ "blocks": blocks(&md, said, &sources, live != 0) }),
        ))
    })
}

/// 一段課文（[`said`]）：`{"text","spans"}`
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_said<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    s: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(said(&string(env, &s)?))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 公式裡的中文字畫得出來() {
        // 手機的系統字型一定有中文；沒裝中文字型的測試機量不出來
        let named = |n: &String| {
            ["CJK", "PingFang", "Heiti", "WenQuanYi"]
                .iter()
                .any(|k| n.contains(k))
        };
        if !(crate::lesson::fonts().faces()).any(|f| f.families.iter().any(|(n, _)| named(n))) {
            return eprintln!("這台沒有中文字型，沒測到");
        }
        let ink = |tex: &str| {
            let png = formula(tex, false, 40., 0).unwrap();
            let map = tiny_skia::Pixmap::decode_png(&png[4..]).unwrap();
            map.pixels().iter().filter(|p| p.alpha() > 128).count()
        };
        assert!(ink(r"\text{寬度}") > 200, "中文字是空白");
        assert!(ink(r"\sqrt{\text{每頭寬度}}") > ink(r"\sqrt{x}") + 400);
    }

    #[test]
    fn a_lesson_line_marks_formulas_where_the_words_are() {
        let v = said("電洞 $n_i^2$ 個");
        assert_eq!(v["text"], "電洞 $n_i^2$ 個");
        assert_eq!(v["spans"], json!([[3, 10, "m", 0, "n_i^2"]]));
        assert_eq!(v["say"], "電洞 nᵢ² 個");
        assert_eq!(
            said("a_1 * b"),
            json!({"text": "a_1 * b", "spans": [], "say": "a_1 * b"})
        );
    }

    #[test]
    fn first_code_bracket_is_visible() {
        use nook_core::typing::{first_visible, tidy};
        for text in ["`[0,` 是開頭", "`[0, 1)` 是半開區間", "`[a](b)` 是原文"] {
            let visible = tidy(text, first_visible(text));
            assert_eq!(blocks(&visible, 0..0, &[], false)[0]["text"], "[");
        }
        assert_eq!(first_visible("[字]("), 0);
    }

    #[test]
    fn 講到的那句_位置照拿掉記號後的字() {
        // 「營收 T_c 」的下標記號拿掉後少字：標的位置要對準畫出來的字
        let t = "營收 T_{c} 很高。再來看成本。";
        let a = t.find("再").unwrap();
        let v = script_said(t, a..t.len());
        let s = v["spans"].as_array().unwrap().last().unwrap().clone();
        let u: Vec<u16> = v["text"].as_str().unwrap().encode_utf16().collect();
        let (x, y) = (
            s[0].as_u64().unwrap() as usize,
            s[1].as_u64().unwrap() as usize,
        );
        assert_eq!(
            (String::from_utf16(&u[x..y]).unwrap().as_str(), &s[2]),
            ("再來看成本。", &json!("said"))
        );
        // 範圍不在字界上就不標，不會 panic
        assert_eq!(script_said("甲乙", 1..3)["spans"], json!([]));
    }

    // mutation：q= 的 from 給 null → 手機點了只開到上次讀的地方，不跳到那句
    #[test]
    fn 書的原句交給_openbook() {
        let v = spot_json("book:12#q=%E5%8E%9F%E5%8F%A5");
        assert_eq!((&v["book"], &v["kind"]), (&json!(12), &Value::Null));
        let from = v["from"].as_str().unwrap();
        assert_eq!(nook_core::reader::quote_in(from).as_deref(), Some("原句"));
        assert_eq!(spot_json("book:12#p=3")["from"], "3");
        let v = spot_json("book:12#p=3&q=a");
        assert_eq!(
            (&v["kind"], &v["from"]),
            (&json!("pdf"), &json!(r#"{"find":"a","page":3}"#))
        );
    }

    /// 每個樣式蓋到的字（照 UTF-16 切，跟 Kotlin 一樣）
    fn marked(b: &Value) -> Vec<(String, String)> {
        let t: Vec<u16> = b["text"].as_str().unwrap().encode_utf16().collect();
        b["spans"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                let (a, e) = (
                    s[0].as_u64().unwrap() as usize,
                    s[1].as_u64().unwrap() as usize,
                );
                (
                    s[2].as_str().unwrap().into(),
                    String::from_utf16(&t[a..e]).unwrap(),
                )
            })
            .collect()
    }
    fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn 正在念的那句_照原文位置標在畫出來的字上() {
        let md = "𠮷先看**均線**。\n\n1. 再看 `ma(20)` 和[頁](wiki:a)。\n   完了。\n2. 甲\\*乙。";
        let said = |x: &str| {
            let a = md.find(x).unwrap();
            let b = blocks(md, a..a + x.len(), &[], false);
            marked(&b[0])
                .into_iter()
                .filter(|(k, _)| k == "said")
                .map(|(_, t)| t)
                .collect::<Vec<_>>()
        };
        assert_eq!(said("𠮷先看**均線**。"), ["𠮷先看", "均線", "。"]);
        assert_eq!(
            said("1. 再看 `ma(20)` 和[頁](wiki:a)。"),
            ["再看 ", "ma(20)", " 和", "頁", "。"]
        );
        // 續行的縮排、清單縮格之後位置還是對的
        assert_eq!(said("完了。"), ["完了。"]);
        // 跳脫過的字對不上原文長度：整塊標，不會標歪
        assert_eq!(said("甲\\*乙。"), ["甲*乙。"]);
        assert!(!blocks(md, 0..0, &[], false).to_string().contains("said"));
    }

    #[test]
    fn 標題_程式碼_表格各成一塊_位置照_utf16() {
        let b = blocks("## 𠮷 重點\n先看**均線**\n再看 `ma(20)`\n\n```py\nx = 1\n\ny\n```\n\n| 股 | 價 |\n|--|--|\n| **甲** | 1 |\n\n完 [頁](wiki:a) <b>", 0..0, &[], false);
        assert_eq!(b.as_array().unwrap().len(), 4, "{b}");
        assert_eq!(b[0]["text"], "𠮷 重點\n先看均線\n再看 ma(20)");
        assert_eq!(
            marked(&b[0]),
            pairs(&[("h2", "𠮷 重點"), ("b", "均線"), ("c", "ma(20)")])
        );
        assert_eq!(b[1]["code"], "x = 1\n\ny");
        assert_eq!(b[2]["table"][0][1]["text"], "價");
        assert_eq!(marked(&b[2]["table"][1][0]), pairs(&[("b", "甲")]));
        assert_eq!(b[3]["text"], "完 頁 <b>");
        assert_eq!(b[3]["spans"][0][3], "wiki:a");
    }

    #[test]
    fn 清單縮排_樣式跟著移_程式碼不另開一塊() {
        let b = blocks(
            "1. 甲\n   - **乙**\n   - 丙\n2. 丁\n\n   ```\n   cmd\n   ```\n\n> 引用",
            0..0,
            &[],
            false,
        );
        assert_eq!(b.as_array().unwrap().len(), 1, "{b}");
        assert_eq!(b[0]["text"], "1. 甲\n　• 乙\n　• 丙\n2. 丁\n　cmd\n\n引用");
        assert_eq!(
            marked(&b[0]),
            pairs(&[("b", "乙"), ("c", "cmd"), ("q", "引用")])
        );
    }

    // mutation：不看出處 → 模型寫的網址在手機點得出去
    #[test]
    fn 外面的網址不在出處裡是一般字() {
        let s = [Source {
            url: "https://a.com/x".into(),
        }];
        let b = blocks(
            "[甲](https://a.com/x) [乙](https://b.com) https://c.com",
            0..0,
            &s,
            false,
        );
        assert_eq!(b[0]["text"], "甲 乙 https://c.com");
        assert_eq!(b[0]["spans"], json!([[0, 1, "a", "https://a.com/x"]]));
    }

    // mutation：圖片帶著網址交給畫面 → 模型寫的外部圖片可能被載，連到外面
    #[test]
    fn 外部圖片只剩說明文字() {
        let s = [Source {
            url: "https://a.com/x.png".into(),
        }];
        let b = blocks(
            "看 ![圖說](https://a.com/x.png) 和 ![](https://b.com/y.png)。",
            0..0,
            &s,
            false,
        );
        assert_eq!(b[0]["text"], "看 圖說 和 。");
        assert!(!b.to_string().contains("http"), "{b}");
    }

    #[test]
    fn 寫到一半的照原文_程式碼先當程式碼() {
        assert_eq!(blocks("看 **均", 0..0, &[], false)[0]["text"], "看 **均");
        assert_eq!(blocks("```py\nx =", 0..0, &[], false)[0]["code"], "x =");
        assert_eq!(blocks("", 0..0, &[], false), json!([]));
        assert_eq!(
            blocks("一行\n兩行", 0..0, &[], false)[0]["text"],
            "一行\n兩行"
        );
    }
    #[test]
    fn nested_link_destination_is_shown_in_one_step() {
        use nook_core::hand::{AskStatus, Hand, Phase};
        let mut h = Hand::default();
        h.open("k".into());
        h.sent("k", 1, "問".into(), None);
        for s in ["[說明](abc(def)", "[說明](abc(def)ghi)再看下一章"] {
            h.status(
                "k",
                1,
                AskStatus {
                    phase: Phase::Writing,
                    partial: Some(s.into()),
                    ..Default::default()
                },
                10,
            );
            if s.ends_with("def)") {
                assert!(h.asks[0].waiting());
            }
        }
        let first = h.asks[0].words(10);
        assert_eq!(first, "[說明](abc(def)ghi)");
        assert_eq!(blocks(&first, 0..0, &[], false)[0]["text"], "說明");
    }

    #[test]
    fn first_rendered_text_skips_empty_labels_and_ended_quotes() {
        use nook_core::hand::{AskStatus, Hand, Phase};
        let mut bad = vec![];
        for (s, want) in [
            ("[](/x)接下來要講的是區間", "接"),
            ("[](/x) [](/y)**接**下來", "接"),
            ("> ~~~rust\n[熱鍋](abc)再下菜", "熱鍋"),
            ("> > ~~~rust\n> [熱鍋](abc)再下菜", "熱鍋"),
        ] {
            let mut h = Hand::default();
            h.open("k".into());
            h.sent("k", 1, "問".into(), None);
            h.status(
                "k",
                1,
                AskStatus {
                    phase: Phase::Writing,
                    partial: Some(s.into()),
                    ..Default::default()
                },
                10,
            );
            let first = h.asks[0].words(10);
            let b = blocks(&first, 0..0, &[], false);
            if !b
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["text"].as_str().is_some_and(|x| x.trim() == want))
            {
                bad.push((s, first, b));
            }
        }
        assert!(bad.is_empty(), "{bad:?}");
    }

    #[test]
    fn teacher_image_prefix_matches_complete_render() {
        use nook_core::hand::{AskStatus, Hand, Phase};
        for (s, first) in [
            (r#"![圖](a "資料(來源")熱鍋"#, "圖"),
            (r#"![](a "資料(來源")熱鍋"#, "熱"),
            (r#"[圖](a "資料(來源")熱鍋"#, "圖"),
            ("![](/x)\n\n---", "———"),
            ("![](/x)\n\n    [提示]", "["),
            ("![](/x)\n\n    ## 標題", "#"),
            ("![](/x)\n\n    -n", "-"),
            ("![](/x)\n\n    [熱鍋](url)", "["),
        ] {
            for phase in [Phase::Writing, Phase::Done] {
                let mut h = Hand::default();
                h.open("k".into());
                h.sent("k", 1, "問".into(), None);
                h.status(
                    "k",
                    1,
                    AskStatus {
                        phase,
                        partial: (phase == Phase::Writing).then(|| s.into()),
                        answer: (phase == Phase::Done).then(|| s.into()),
                        ..Default::default()
                    },
                    10,
                );
                let render = |h: &Hand| blocks(&h.asks[0].words(10), 0..0, &[], false);
                let b = render(&h);
                assert!(
                    b[0]["text"] == first || b[0]["code"] == first,
                    "{phase:?} {s} {b}"
                );
                for _ in 0..30 {
                    h.step(50);
                }
                assert_eq!(render(&h), blocks(s, 0..0, &[], false), "{phase:?} {s}");
            }
        }
    }

    #[test]
    fn teacher_images_follow_markdown_context() {
        use nook_core::hand::{AskStatus, Hand, Phase};
        for (s, kind, expected) in [
            ("    ![](/x)", "code", "![](/x)"),
            ("\t![](/x)", "code", "![](/x)"),
            ("![](/x)\n\n    ![](/y)", "code", "![](/y)"),
            ("![](a b)", "text", "![](a b)"),
            ("> ![](/x)", "text", "（圖片沒有說明文字）"),
            ("**![](/x)**", "text", "（圖片沒有說明文字）"),
            ("# ![](/x)", "text", "（圖片沒有說明文字）"),
            ("[![](/x)](/y)熱鍋", "text", "熱鍋"),
        ] {
            for phase in [Phase::Writing, Phase::Done] {
                let mut h = Hand::default();
                h.open("k".into());
                h.sent("k", 1, "問".into(), None);
                h.status(
                    "k",
                    1,
                    AskStatus {
                        phase,
                        partial: (phase == Phase::Writing).then(|| s.into()),
                        answer: (phase == Phase::Done).then(|| s.into()),
                        ..Default::default()
                    },
                    10,
                );
                let a = &h.asks[0];
                let waiting = phase == Phase::Writing && expected.starts_with('（');
                assert_eq!(a.waiting(), waiting, "{s}");
                if expected == "熱鍋" {
                    assert_eq!(blocks(&a.words(10), 0..0, &[], false)[0]["text"], "熱");
                }
                for _ in 0..30 {
                    h.step(50);
                }
                if !waiting {
                    assert_eq!(
                        blocks(&h.asks[0].words(1510), 0..0, &[], false)[0][kind],
                        expected,
                        "{s}"
                    );
                }
            }
        }
    }

    #[test]
    fn teacher_only_empty_images() {
        use nook_core::hand::{AskStatus, Hand, Phase};
        let mut h = Hand::default();
        h.open("k".into());
        h.sent("k", 1, "問".into(), None);
        for phase in [Phase::Writing, Phase::Done] {
            let text = "![](/x) ![](https://example.org/(a))";
            h.status(
                "k",
                1,
                AskStatus {
                    phase,
                    partial: (phase == Phase::Writing).then(|| text.into()),
                    answer: (phase == Phase::Done).then(|| text.into()),
                    ..Default::default()
                },
                10,
            );
            for _ in 0..15 {
                let a = &h.asks[0];
                assert_eq!(a.waiting(), phase == Phase::Writing);
                let b = blocks(&a.words(10), 0..0, &[], false);
                assert!(
                    b[0]["text"].as_str().is_some_and(|s| !s.trim().is_empty())
                        && !b.to_string().contains("http")
                );
                h.step(50);
            }
        }
    }

    #[test]
    fn teacher_image_uses_alt_or_next_word() {
        use nook_core::hand::{AskStatus, Hand, Phase};
        for phase in [Phase::Writing, Phase::Done] {
            for (s, first) in [
                ("![](/x)熱鍋再下菜", "熱"),
                ("![](https://b.com/y.png)熱鍋再下菜", "熱"),
                ("![圖說](/x)熱鍋再下菜", "圖說"),
                ("![](/x)![](/y)熱鍋", "熱"),
                ("!好", "!"),
                ("`![](/x)`", "!"),
            ] {
                let mut h = Hand::default();
                h.open("k".into());
                h.sent("k", 1, "問".into(), None);
                for end in s.char_indices().map(|(i, _)| i).skip(1).chain([s.len()]) {
                    let mut reply = AskStatus::default();
                    if end == s.len() && phase == Phase::Done {
                        reply.phase = Phase::Done;
                        reply.answer = Some(s.into());
                    } else {
                        reply.phase = Phase::Writing;
                        reply.partial = Some(s[..end].into());
                    }
                    h.status("k", 1, reply, 10);
                    let a = &h.asks[0];
                    if &s[..end] == "![](/x)" {
                        assert!(a.waiting());
                    }
                    let b = blocks(&a.words(10), 0..0, &[], false);
                    assert!(!b.as_array().unwrap().is_empty(), "{s} {end}");
                }
                for tick in 0..15 {
                    let a = &h.asks[0];
                    let b = blocks(&a.words(10 + tick * 50), 0..0, &[], false);
                    assert!(
                        !a.waiting() && b[0]["text"].as_str().is_some_and(|t| t.starts_with(first)),
                        "{s} {tick} {b}"
                    );
                    h.step(50);
                }
            }
        }
    }

    #[test]
    fn teacher_first_rendered_block() {
        use nook_core::hand::{AskStatus, Hand, Phase};
        let mut blank = vec![];
        for phase in [Phase::Writing, Phase::Done] {
            for s in [
                "> ~~~python\n> >>>\n> ~~~",
                "> > ~~~python\n> > >>>\n> > ~~~",
                "~~~python\n>>>\n~~~",
                "> ~~~python\n接著說",
                "> ~~~rust\n> let x = 1;\n> ~~~",
                "> ```python\n> print(1)\n> ```",
                "~~~rust\r\n# hello\r\n~~~",
                "~~~rust\nlet x = 1;\n~~~",
                "熱鍋",
                "**熱鍋**",
                "## 熱鍋",
                "[0, 1] 是閉區間。",
                "[鍋](abc)再下菜",
                "```python\nprint(1)\n```",
                "```\n[1, 2]\n```",
                "`[0,` 是開頭",
            ] {
                let mut h = Hand::default();
                h.open("k".into());
                h.sent("k", 1, "問".into(), None);
                let mut reply = AskStatus {
                    phase,
                    ..Default::default()
                };
                if phase == Phase::Writing {
                    reply.partial = Some(s.into());
                } else {
                    reply.answer = Some(s.into());
                }
                h.status("k", 1, reply, 10);
                let a = &h.asks[0];
                let md = a.words(10);
                let b = blocks(&md, 0..0, &[], false);
                if a.waiting()
                    || !b.as_array().unwrap().iter().any(|v| {
                        ["code", "text"]
                            .iter()
                            .any(|k| v[*k].as_str().is_some_and(|x| !x.trim().is_empty()))
                    })
                {
                    blank.push((phase, s, a.waiting(), md, b));
                }
            }
        }
        assert!(blank.is_empty(), "{blank:?}");
    }
}
