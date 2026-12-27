//! 問過的地方（#1211）：他對影音哪一句、哪一段問過 Natasha，那句旁邊做記號，點了看回當時她怎麼回答。
//! 後端照他說話時看到哪裡記（`fields=marks&media=<id>`），這裡只把每一則掛到字幕的某一句。電腦、手機同一份。

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::api::{lenient, Client, Result};
use crate::media::Cue;

/// 他問過的一則
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Mark {
    /// 他說的那則在對話裡的 id（「到對話裡看前後」跳過去）
    pub id: i64,
    /// 什麼時候問的（ISO）
    pub at: Option<String>,
    /// 他問的那句
    pub said: String,
    /// 她回的那則 id；還沒回是 None
    pub reply: Option<i64>,
    /// 她回的內容；還沒回、舊後端沒給是 None
    pub answer: Option<String>,
    /// 她那則的圖，畫在 answer 下面；後端沒給是 None
    #[serde(deserialize_with = "crate::hand::drawn")]
    pub figure: Option<crate::lesson::Figure>,
    /// 問的時候播到哪
    pub position_ms: Option<i64>,
    /// 他選的字（「講解這句」送的是那句字幕）；沒選是空的
    pub selection: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Marks {
    #[serde(deserialize_with = "lenient")]
    marks: Vec<Mark>,
}

impl Mark {
    /// 寫在那則上面的時間：`12/26 00:19`
    pub fn when(&self) -> String {
        (self.at.as_deref())
            .and_then(crate::links::tpe_md_hm)
            .unwrap_or_default()
    }
}

impl Client {
    /// 這集影音他問過的地方，舊的在前
    pub fn asked_media(&self, media: &str) -> Result<Vec<Mark>> {
        let q = [("fields", "marks".to_owned()), ("media", media.to_owned())];
        let m: Marks = self.get_json("/knowledge/agents/chief", &q)?;
        Ok(m.marks)
    }
}

/// 比對用：只留字母數字（含中日韓），英文轉小寫
fn plain(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// 選的字從哪一句開始：播到的那句前後三句裡找，字對得上、離播到的最近的；
/// 對不上（字幕換過）或沒選字，掛在播到的那句（兩句中間算剛念完的那句，同 [`crate::media::line_at`]）
fn cue_of(cues: &[Cue], m: &Mark) -> Option<usize> {
    let pos = m.position_ms?;
    let here = cues.partition_point(|c| c.start_ms <= pos).checked_sub(1);
    let here = here.unwrap_or(0).min(cues.len().checked_sub(1)?);
    let sel = plain(&m.selection);
    if sel.is_empty() {
        return Some(here);
    }
    let head: String = sel.chars().take(16).collect();
    let fits = |i: usize| {
        let c = plain(&cues[i].text);
        !c.is_empty() && (c.contains(&head) || sel.starts_with(&c))
    };
    let near = here.saturating_sub(3)..(here + 4).min(cues.len());
    Some(
        near.filter(|&i| fits(i))
            .min_by_key(|&i| i.abs_diff(here))
            .unwrap_or(here),
    )
}

/// 每一句字幕問過哪幾則（`marks` 的索引，舊的在前）；沒有位置的不掛
pub fn on_cues(cues: &[Cue], marks: &[Mark]) -> BTreeMap<usize, Vec<usize>> {
    let mut out: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (k, m) in marks.iter().enumerate() {
        if let Some(i) = cue_of(cues, m) {
            out.entry(i).or_default().push(k);
        }
    }
    out
}

/// 框裡那則的標題：`12/26 00:19 · 問「那段的開頭…」`（選的字長就截）。
/// 選的就是掛的那句（`line`）時不寫：框就在那句底下
pub fn head(m: &Mark, line: &str) -> String {
    let when = m.when();
    let same = plain(&m.selection) == plain(line);
    let sel: String = if same {
        String::new()
    } else {
        m.selection.trim().chars().take(24).collect()
    };
    let more = if m.selection.trim().chars().count() > 24 {
        "…"
    } else {
        ""
    };
    match (when.is_empty(), sel.is_empty()) {
        (_, true) => when,
        (true, false) => format!("問「{sel}{more}」"),
        (false, false) => format!("{when} · 問「{sel}{more}」"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cues() -> Vec<Cue> {
        serde_json::from_value(json!([
            [0, 4000, "So the market opened higher.", false],
            [4000, 3000, "Then the Fed spoke,", false],
            [7000, 3000, "and everything changed.", false],
            [10000, 5000, "Bond yields jumped overnight.", false],
            [20000, 2000, "", false]
        ]))
        .unwrap()
    }

    fn mark(id: i64, pos: Option<i64>, sel: &str) -> Mark {
        Mark {
            id,
            position_ms: pos,
            selection: sel.into(),
            ..Default::default()
        }
    }

    // mutation：只看位置 → 選了前一句的字掛到播到的那句；舊的、新的順序反 → 框裡最新的跑到最上面
    #[test]
    fn 掛到選的那句_同一句問兩次排在一起() {
        let c = cues();
        let m = vec![
            mark(1, Some(8000), "Then the Fed spoke, and everything"),
            mark(2, Some(11000), ""),
            mark(3, Some(5000), "the fed spoke"),
            mark(4, Some(12000), "完全不在字幕裡的字"),
            mark(5, None, "Bond yields"),
            mark(6, Some(15500), ""),
            mark(7, Some(-5), ""),
        ];
        let on = on_cues(&c, &m);
        assert_eq!(
            on.get(&1),
            Some(&vec![0, 2]),
            "跨兩句的掛在第一句；舊的在前"
        );
        assert_eq!(
            on.get(&3),
            Some(&vec![1, 3, 5]),
            "對不上、兩句中間的掛播到的那句"
        );
        assert_eq!(on.get(&0), Some(&vec![6]), "開頭之前算第一句");
        assert_eq!(
            on.values().map(Vec::len).sum::<usize>(),
            6,
            "沒有位置的不掛"
        );
        assert!(on_cues(&[], &m).is_empty());
    }

    // mutation：拿掉「前後三句」→ 遠處同一句被拿來掛；拿掉「離最近」→ 掛到前面那個同句
    #[test]
    fn 同一句在一集出現好幾次_掛最近的_附近沒有就掛播到的() {
        let c: Vec<Cue> = (0..14)
            .map(|i| {
                let t = if [1, 5, 9].contains(&i) {
                    "Yes.".to_string()
                } else {
                    format!("Line {i}.")
                };
                serde_json::from_value(json!([i * 1000, 1000, t, false])).unwrap()
            })
            .collect();
        let on = on_cues(
            &c,
            &[mark(1, Some(8000), "Yes."), mark(2, Some(13000), "Yes.")],
        );
        assert_eq!(on.get(&9), Some(&vec![0]), "{on:?}");
        assert_eq!(on.get(&13), Some(&vec![1]), "{on:?}");
    }

    #[test]
    fn 讀後端給的() {
        let v = json!({"marks": [
            {"id": 9, "at": "2026-12-25T16:19:00Z", "said": "這句什麼意思", "reply": 10,
             "answer": "他是說…", "position_ms": 61000, "selection": "那句"},
            {"id": 11, "said": "還沒回", "reply": null, "position_ms": 3},
            "壞的"
        ]});
        let m: Marks = serde_json::from_value(v).unwrap();
        assert_eq!(m.marks.len(), 2);
        assert_eq!(m.marks[0].when(), "12/26 00:19");
        assert_eq!(head(&m.marks[0], "別句"), "12/26 00:19 · 問「那句」");
        assert_eq!(
            head(&m.marks[0], "那句。"),
            "12/26 00:19",
            "問的就是這句不重寫"
        );
        assert_eq!(
            (m.marks[1].reply, m.marks[1].answer.as_deref()),
            (None, None)
        );
        let long = mark(1, Some(0), &"a".repeat(30));
        assert_eq!(head(&long, ""), format!("問「{}…」", "a".repeat(24)));
    }

    #[test]
    fn 打的網址() {
        use crate::api::tests::{client, reply, serve_many};
        let (base, h) = serve_many(vec![reply("200 OK", "", br#"{"marks":[]}"#)]);
        assert!(client(&base).asked_media("vid1").unwrap().is_empty());
        let first = h.join().unwrap()[0]
            .lines()
            .next()
            .unwrap()
            .replace("%2c", ",");
        assert!(first.contains("/chief?fields=marks&media=vid1 "), "{first}");
    }
}
