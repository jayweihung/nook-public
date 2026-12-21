//! Natasha 的回答（markdown）切成幾塊純文字給 Kotlin 畫：不經過 HTML，Kotlin 只照位置套字型。
//! 寫到一半的（**、``` 還沒收）照 markdown 的規則：記號先照原文，程式碼先當程式碼。

use markdown::{mdast::Node, to_mdast, ParseOptions};
use nook_core::lesson::{runs, RunKind};
use serde_json::{json, Value};

use crate::{call, string, text};
use jni::objects::{JClass, JString};
use jni::sys::jstring;
use jni::JNIEnv;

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

struct Doc<'a> {
    md: &'a str,
    out: Vec<Value>,
    run: Run,
}

/// `[{"text","spans":[[a,b,"b"|"i"|"s"|"c"|"q"|"h1"…"h6"|"a"(,網址)]]} | {"code"} | {"table":[[{"text","spans"}]]}]`，表格第一列是欄名
pub fn blocks(md: &str) -> Value {
    let mut d = Doc {
        md,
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

    /// 沒特別處理的（HTML、註腳、連結定義）：照原文，不漏字
    fn raw(&mut self, n: &Node) {
        if let Some(p) = n.position() {
            self.run.push(&self.md[p.start.offset..p.end.offset]);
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
                Node::Text(t) => self.run.push(&t.value),
                Node::Strong(x) => self.mark("b", None, |d| d.inline(&x.children)),
                Node::Emphasis(x) => self.mark("i", None, |d| d.inline(&x.children)),
                Node::Delete(x) => self.mark("s", None, |d| d.inline(&x.children)),
                Node::InlineCode(c) => self.mark("c", None, |d| d.run.push(&c.value)),
                Node::Link(l) => self.mark("a", Some(&l.url), |d| d.inline(&l.children)),
                Node::Image(i) => self.run.push(&i.alt),
                Node::Break(_) => self.run.push("\n"),
                _ => self.raw(n),
            }
        }
    }
}

/// Natasha 的連結點回哪裡（[`nook_core::spot`]）：`{"book":id,"kind","from"}`（from 是劃線那種位置字串，給 openBook）、
/// `{"media":id,"ms"}`、`{"design","file","line"}`；不認得是 `{}`。沒寫位置的欄位是 null
fn spot_json(url: &str) -> Value {
    use nook_core::reader::At;
    use nook_core::spot::{parse, Spot};
    match parse(url) {
        Some(Spot::Wiki(slug)) => json!({ "wiki": slug }),
        Some(Spot::Book { id, at }) => {
            let (kind, from) = match at {
                Some(At::Page(p)) => (Some("pdf"), Some(p.to_string())),
                Some(At::Cfi(c)) => (Some("epub"), Some(c)),
                None => (None, None),
            };
            json!({ "book": id, "kind": kind, "from": from })
        }
        Some(Spot::Media { id, ms }) => json!({ "media": id, "ms": ms.unwrap_or(-1) }),
        Some(Spot::Chip { design, file, line }) => {
            json!({ "design": design, "file": file, "line": line.unwrap_or(0) })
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
) -> jstring {
    call(env, |env| {
        let md = string(env, &md)?;
        Ok(text(json!({ "blocks": blocks(&md) })))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn 標題_程式碼_表格各成一塊_位置照_utf16() {
        let b = blocks("## 𠮷 重點\n先看**均線**\n再看 `ma(20)`\n\n```py\nx = 1\n\ny\n```\n\n| 股 | 價 |\n|--|--|\n| **甲** | 1 |\n\n完 [頁](wiki:a) <b>");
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
        let b = blocks("1. 甲\n   - **乙**\n   - 丙\n2. 丁\n\n   ```\n   cmd\n   ```\n\n> 引用");
        assert_eq!(b.as_array().unwrap().len(), 1, "{b}");
        assert_eq!(b[0]["text"], "1. 甲\n　• 乙\n　• 丙\n2. 丁\n　cmd\n\n引用");
        assert_eq!(
            marked(&b[0]),
            pairs(&[("b", "乙"), ("c", "cmd"), ("q", "引用")])
        );
    }

    #[test]
    fn 寫到一半的照原文_程式碼先當程式碼() {
        assert_eq!(blocks("看 **均")[0]["text"], "看 **均");
        assert_eq!(blocks("```py\nx =")[0]["code"], "x =");
        assert_eq!(blocks(""), json!([]));
        assert_eq!(blocks("一行\n兩行")[0]["text"], "一行\n兩行");
    }
}
