//! 程式練習的另外三種作答（#1210）：填空、選行、排順序。手機打 Python 累，先給挖了洞的程式，填好的組成
//! 完整程式，照樣走 [`super::code`] 送出、判題。題目帶的是 [`Parts`]，他填的是 [`Fill`]。
//! 只有 `⟦1⟧`、`⟦2⟧`… 是洞；對不上的題目（[`Parts::ok`]）當作沒有，照舊整段寫。

use serde::{Deserialize, Serialize};

use crate::api::lenient;

/// 還沒填的洞在組好的程式裡長這樣（只給問 Natasha 時看；有洞的送不出去）
const HOLE: &str = "___";
/// 一格最多幾個字
pub const BLANK_MAX: usize = 200;

/// 題目挖好的洞：`blanks` 是填空、選行（帶 options 的那格用選的），`lines` 是排順序（打散的行，可能多一兩行用不到的）
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Parts {
    pub template: String,
    #[serde(deserialize_with = "lenient")]
    pub blanks: Vec<Blank>,
    #[serde(deserialize_with = "lenient")]
    pub lines: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Blank {
    pub hint: String,
    #[serde(deserialize_with = "lenient")]
    pub options: Vec<String>,
}

/// 起頭程式的一段：照抄的字、第幾個洞（從 0 起）
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Piece<'a> {
    Text(&'a str),
    Hole(usize),
}

impl Parts {
    /// 洞剛好是 1..=n、每個一次；填空和排順序只能是其中一種
    pub fn ok(&self) -> bool {
        let n = match (self.blanks.len(), self.lines.len()) {
            (n, 0) => n,
            (0, 2..) => 1,
            _ => 0,
        };
        let mut holes: Vec<usize> = (self.pieces().iter())
            .filter_map(|p| match p {
                Piece::Hole(i) => Some(*i),
                Piece::Text(_) => None,
            })
            .collect();
        holes.sort_unstable();
        n > 0
            && holes.into_iter().eq(0..n)
            && !self.lines.iter().any(|l| l.contains('\n'))
            && !(self.blanks.iter()).any(|b| b.options.iter().any(|o| o.contains('\n')))
    }

    pub fn ordering(&self) -> bool {
        !self.lines.is_empty()
    }

    /// 起頭程式照洞切開
    pub fn pieces(&self) -> Vec<Piece<'_>> {
        let (mut out, mut rest) = (vec![], self.template.as_str());
        let mut from = 0;
        while let Some(a) = rest[from..].find('⟦').map(|a| a + from) {
            let inner = a + '⟦'.len_utf8();
            let hole = rest[inner..].find('⟧').and_then(|n| {
                let i: usize = rest[inner..inner + n].parse().ok()?;
                Some((i.checked_sub(1)?, inner + n + '⟧'.len_utf8()))
            });
            let Some((i, end)) = hole else {
                from = inner;
                continue;
            };
            if a > 0 {
                out.push(Piece::Text(&rest[..a]));
            }
            out.push(Piece::Hole(i));
            (rest, from) = (&rest[end..], 0);
        }
        if !rest.is_empty() {
            out.push(Piece::Text(rest));
        }
        out
    }
}

/// 他填的：每格的字、排好的是第幾行（[`Parts::lines`] 的位置）
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fill {
    blanks: Vec<String>,
    order: Vec<usize>,
}

/// 存在這台的那份：排好的存整行字，題目換了順序或改了行也對得回來
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    /// 上次用的是整段寫
    pub whole: bool,
    blanks: Vec<String>,
    lines: Vec<String>,
}

impl Fill {
    /// `kept` 對不上現在的題目的那幾格不要
    pub fn new(p: &Parts, kept: &Kept) -> Fill {
        let mut f = Fill {
            blanks: vec![String::new(); p.blanks.len()],
            order: vec![],
        };
        if kept.blanks.len() == p.blanks.len() {
            for (i, s) in kept.blanks.iter().enumerate() {
                f.put(p, i, s);
            }
        }
        for l in &kept.lines {
            let at = (0..p.lines.len()).find(|i| p.lines[*i] == *l && !f.order.contains(i));
            f.order.extend(at);
        }
        f
    }

    pub fn keep(&self, p: &Parts, whole: bool) -> Kept {
        Kept {
            whole,
            blanks: self.blanks.clone(),
            lines: self.order.iter().map(|i| p.lines[*i].clone()).collect(),
        }
    }

    /// 填一格（空的是清掉）：換行、控制字元拿掉，太長的截掉；用選的那格只收選項裡有的
    pub fn put(&mut self, p: &Parts, i: usize, s: &str) {
        let (Some(b), Some(at)) = (p.blanks.get(i), self.blanks.get_mut(i)) else {
            return;
        };
        if b.options.is_empty() {
            *at = (s.chars().filter(|c| !c.is_control()))
                .take(BLANK_MAX)
                .collect();
        } else if s.is_empty() || b.options.iter().any(|o| o == s) {
            *at = s.to_owned();
        }
    }

    /// 排順序：點一行。還沒排的接在最後，排好的退回去
    pub fn tap(&mut self, p: &Parts, line: usize) {
        match self.order.iter().position(|i| *i == line) {
            Some(at) => {
                self.order.remove(at);
            }
            None if line < p.lines.len() => self.order.push(line),
            None => {}
        }
    }

    pub fn clear(&mut self) {
        self.blanks.iter_mut().for_each(String::clear);
        self.order.clear();
    }

    pub fn blanks(&self) -> &[String] {
        &self.blanks
    }

    pub fn order(&self) -> &[usize] {
        &self.order
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty() && self.blanks.iter().all(|s| s.trim().is_empty())
    }

    /// 還不能送的原因。排順序有幾行是用不到的，不說還差幾行（那等於講答案）
    pub fn missing(&self, p: &Parts) -> Option<String> {
        if p.ordering() {
            return (self.order.is_empty()).then(|| "還沒排：點下面的行，照順序放進去".into());
        }
        let n = self.blanks.iter().filter(|s| s.trim().is_empty()).count();
        (n > 0).then(|| format!("還有 {n} 格沒填"))
    }

    /// 組成完整的程式。他填的字裡就算有 ⟦1⟧ 也照抄，不再當洞
    pub fn program(&self, p: &Parts) -> String {
        let lines = || {
            let l: Vec<&str> = self.order.iter().map(|i| p.lines[*i].as_str()).collect();
            l.join("\n")
        };
        (p.pieces().into_iter())
            .map(|x| match x {
                Piece::Text(s) => s.to_owned(),
                Piece::Hole(_) if p.ordering() && !self.order.is_empty() => lines(),
                Piece::Hole(i) => match self.blanks.get(i).map(|s| s.trim()) {
                    Some(s) if !s.is_empty() => s.to_owned(),
                    _ => HOLE.to_owned(),
                },
            })
            .collect()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn blanks() -> Parts {
        serde_json::from_value(json!({
            "template": "def softmax(x):\n    z = ⟦1⟧\n    return ⟦2⟧\n",
            "blanks": [{"hint": "先減掉最大值"}, {"hint": "除以總和", "options": ["e / e.sum()", "e"]}],
        }))
        .unwrap()
    }

    pub(crate) fn order() -> Parts {
        serde_json::from_value(json!({
            "template": "def f(a):\n⟦1⟧\n    return s\n",
            "lines": ["        s += x", "    s = 0", "    s = 1", "    for x in a:"],
        }))
        .unwrap()
    }

    // mutation：洞重複也算 ok → 前幾個 assert；put 不核選項 → "亂填" 進得去；program 再掃一次 → 他打的 ⟦2⟧ 被換掉
    #[test]
    fn 填空和選行_組成完整程式_沒填的送不出去() {
        let p = blanks();
        assert!(p.ok());
        let mut f = Fill::new(&p, &Kept::default());
        assert!(f.is_empty());
        assert_eq!(f.missing(&p).unwrap(), "還有 2 格沒填");
        assert_eq!(
            f.program(&p),
            "def softmax(x):\n    z = ___\n    return ___\n"
        );
        f.put(&p, 0, " x - ⟦2⟧\n ");
        f.put(&p, 1, "亂填");
        assert_eq!(f.missing(&p).unwrap(), "還有 1 格沒填");
        f.put(&p, 1, "e");
        f.put(&p, 9, "沒這格");
        assert_eq!(f.missing(&p), None);
        assert_eq!(
            f.program(&p),
            "def softmax(x):\n    z = x - ⟦2⟧\n    return e\n"
        );
        // 存了再開一樣；題目改了格數就不套
        let k: Kept =
            serde_json::from_str(&serde_json::to_string(&f.keep(&p, true)).unwrap()).unwrap();
        assert!(k.whole);
        assert_eq!(Fill::new(&p, &k), f);
        let mut one = p.clone();
        one.blanks.pop();
        assert!(!one.ok(), "洞比格子多");
        assert!(Fill::new(&one, &k).is_empty());
        // 選項換過：那格不留
        let mut other = p.clone();
        other.blanks[1].options = vec!["e / 2".into()];
        assert_eq!(Fill::new(&other, &k).blanks()[1], "");
        f.clear();
        assert!(f.is_empty());
    }

    // mutation：tap 不退 → order 留著 1；keep 存位置 → 題目換順序後排錯
    #[test]
    fn 排順序_點了排進去_再點退回去_題目換順序也對得回來() {
        let p = order();
        assert!(p.ok() && p.ordering());
        let mut f = Fill::new(&p, &Kept::default());
        assert!(f.missing(&p).unwrap().starts_with("還沒排"));
        for i in [2, 1, 3, 0, 9] {
            f.tap(&p, i);
        }
        f.tap(&p, 2);
        assert_eq!(f.order(), [1, 3, 0]);
        assert_eq!(f.missing(&p), None);
        let want = "def f(a):\n    s = 0\n    for x in a:\n        s += x\n    return s\n";
        assert_eq!(f.program(&p), want);
        let mut turned = p.clone();
        turned.lines.reverse();
        assert_eq!(
            Fill::new(&turned, &f.keep(&p, false)).program(&turned),
            want
        );
    }

    #[test]
    fn 對不上的題目當作沒有() {
        let bad = |v: serde_json::Value| !serde_json::from_value::<Parts>(v).unwrap().ok();
        assert!(bad(json!({})));
        assert!(bad(json!({"template": "a ⟦1⟧ ⟦1⟧", "blanks": [{}, {}]})));
        assert!(bad(json!({"template": "a ⟦0⟧", "blanks": [{}]})));
        assert!(bad(json!({"template": "沒有洞 ⟦x⟧ ⟦", "blanks": [{}]})));
        assert!(bad(
            json!({"template": "⟦1⟧", "blanks": [{}], "lines": ["a", "b"]})
        ));
        assert!(bad(
            json!({"template": "⟦1⟧", "blanks": [{"options": ["a\nb"]}]})
        ));
        let p: Parts =
            serde_json::from_value(json!({"template": "⟦x⟧⟦1⟧", "blanks": [{}]})).unwrap();
        assert_eq!(p.pieces(), [Piece::Text("⟦x⟧"), Piece::Hole(0)]);
    }
}
