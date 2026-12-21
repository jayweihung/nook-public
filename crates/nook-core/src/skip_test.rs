//! 跳級小考（後端 tutor/skip_test）：按「從這一節開始往下」會跳過 2 節以上時，可以先考一下再跳。
//! 被跳過的節每節 2 題，全對的節直接算過關；有錯的節建議從最早沒過的那一節開始（他按了才跳）。

use serde::Deserialize;

use crate::api::{check_detail, ApiError, Client, Result};
use crate::classroom::{sent_failure, stopped_words, url_seg};

/// 課綱上的一節：no 是「章序-節序」
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Ref {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub no: String,
    #[serde(default)]
    pub title: String,
}

impl Ref {
    pub fn name(&self) -> String {
        format!("{} {}", self.no, self.title)
    }
}

fn names(l: &[Ref]) -> String {
    l.iter().map(Ref::name).collect::<Vec<_>>().join("、")
}

/// 按「從這一節開始往下」會跳過哪幾節、這次考得到哪幾節（GET …/syllabus/skip/{key}，不叫 AI）
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Plan {
    #[serde(default)]
    pub target: Ref,
    #[serde(default)]
    skipped: Vec<Ref>,
    #[serde(default)]
    test: Vec<Ref>,
    #[serde(default)]
    untested: Vec<Ref>,
    /// 跳過 2 節以上、而且有考得到的：才問要不要先考
    #[serde(default)]
    pub offer: bool,
}

pub const TEST_LABEL: &str = "先考一下";
pub const JUMP_LABEL: &str = "不考直接跳";
pub const SUBMIT_LABEL: &str = "交卷";
/// 出題中每 3 秒收一次，最多收幾次（約 3 分鐘）；超過就停，留「再看一次」給人按
pub const POLL_MAX: u32 = 60;
pub const POLL_STOPPED: &str = "出題比平常久，先停下來；好了按「再看一次」";

impl Plan {
    pub fn text(&self) -> String {
        let mut s = format!(
            "從 {} 開始會跳過 {} 節。可以先考一下：考 {}，每節 2 題，全對的節直接算過關。",
            self.target.name(),
            self.skipped.len(),
            names(&self.test)
        );
        if !self.untested.is_empty() {
            s += &format!(
                "{} 沒有教材出不了題，只是跳過、不算過關。",
                names(&self.untested)
            );
        }
        s
    }
}

/// 一次跳級小考（POST …/skiptest/{id}/settle、…/submit 回的）
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Test {
    pub id: i64,
    /// queued、thinking、ready（只有題目）、done（交過卷：正解與結果）、failed
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    ahead: usize,
    #[serde(default)]
    teacher_wait: Option<String>,
    #[serde(default)]
    pub questions: Vec<Question>,
    #[serde(default)]
    pub result: Option<Outcome>,
    #[serde(default)]
    tested: Vec<Ref>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Question {
    #[serde(default)]
    pub section: Option<Ref>,
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub choices: Vec<String>,
    /// 交卷後才有
    #[serde(default)]
    pub answer: Option<usize>,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub picked: Option<usize>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Outcome {
    #[serde(default)]
    passed: Vec<Ref>,
    #[serde(default)]
    failed: Vec<Ref>,
    /// 建議從哪一節開始：最早沒過的那一節；都過了就是原本選的
    #[serde(default)]
    pub start: Option<Ref>,
}

impl Test {
    /// 還在出題：過一下再收一次
    pub fn waiting(&self) -> bool {
        matches!(self.phase.as_str(), "queued" | "thinking")
    }

    /// 題目上面那一句
    pub fn text(&self) -> String {
        match self.phase.as_str() {
            "queued" => {
                let mut s = "排隊等老師出題".to_owned();
                if self.ahead > 0 {
                    s += &format!("（前面還有 {} 件）", self.ahead);
                }
                if let Some(w) = &self.teacher_wait {
                    s += &format!("，{}", stopped_words("老師", w));
                }
                s + "。"
            }
            "thinking" => "老師在出題，一兩分鐘。".into(),
            "ready" => format!(
                "考 {}，每節 2 題；全對的節直接算過關。每一題選一個再交卷。",
                names(&self.tested)
            ),
            "done" => self.result.as_ref().map_or(String::new(), |r| {
                let start = r.start.as_ref().map(Ref::name).unwrap_or_default();
                if r.failed.is_empty() {
                    format!("全對，{} 都算過關。可以從 {start} 開始。", names(&r.passed))
                } else {
                    let ok = if r.passed.is_empty() {
                        String::new()
                    } else {
                        format!("過關：{}。", names(&r.passed))
                    };
                    format!(
                        "{ok}沒過：{}。建議從 {start} 開始（按了才會跳）。",
                        names(&r.failed)
                    )
                }
            }),
            _ => format!(
                "這次沒出成題{}。可以再考一次，或不考直接跳。",
                (self.error.as_deref())
                    .filter(|e| !e.is_empty() && *e != "這次沒出成題")
                    .map_or(String::new(), |e| format!("（{e}）"))
            ),
        }
    }

    /// 每一題都選了才能交：照題目順序的選項
    pub fn picks(&self, picked: &[Option<usize>]) -> Option<Vec<usize>> {
        (picked.len() == self.questions.len())
            .then(|| picked.iter().copied().collect::<Option<Vec<_>>>())
            .flatten()
            .filter(|p| !p.is_empty())
    }
}

impl Question {
    /// 交卷後每一題那一句：對了、錯了（正解是哪個）＋講解
    pub fn verdict(&self) -> Option<String> {
        let (a, p) = (self.answer?, self.picked?);
        let why = self.why.as_deref().filter(|w| !w.is_empty());
        let head = if a == p {
            "對".to_owned()
        } else {
            format!("錯，正解是「{}」", self.choices.get(a).map_or("", |s| s))
        };
        Some(why.map_or(head.clone(), |w| format!("{head}：{w}")))
    }
}

/// 沒送成那一句：額度、不能考（不到 2 節、沒教材）照後端原話
pub fn failure(e: &ApiError) -> String {
    match e {
        ApiError::Refused(409 | 429, d) if !d.is_empty() => format!("沒有送出：{d}"),
        e => sent_failure(e),
    }
}

impl Client {
    /// 從這一節開始往下會跳過哪幾節、要不要問「先考一下」
    pub fn skip_plan(&self, tutor: &str, key: &str) -> Result<Plan> {
        let path = format!(
            "/knowledge/agents/tutor/{}/syllabus/skip/{}",
            url_seg(tutor),
            url_seg(key)
        );
        self.get_json(&path, &[])
    }

    /// 先考一下：排進佇列就回這次考試的 id（出題要一兩分鐘，之後用 [`Self::settle_skip_test`] 收）
    pub fn start_skip_test(&self, tutor: &str, key: &str) -> Result<i64> {
        let path = format!(
            "/knowledge/agents/tutor/{}/syllabus/skiptest",
            url_seg(tutor)
        );
        let mut r = (self.post(&path, &serde_json::json!({ "section_key": key })))
            .and_then(check_detail)?;
        let v = r.body_mut().read_json::<serde_json::Value>()?;
        v["id"].as_i64().ok_or(ApiError::Http(500))
    }

    /// 收一次：題目回來了後端就驗、存；回進度或題目
    pub fn settle_skip_test(&self, tutor: &str, id: i64) -> Result<Test> {
        let path = format!(
            "/knowledge/agents/tutor/{}/skiptest/{id}/settle",
            url_seg(tutor)
        );
        let mut r = (self.post(&path, &serde_json::json!({}))).and_then(check_detail)?;
        Ok(r.body_mut().read_json()?)
    }

    /// 交卷：每一題選哪一個（照題目順序）；回結果與正解
    pub fn submit_skip_test(&self, tutor: &str, id: i64, picks: &[usize]) -> Result<Test> {
        let path = format!(
            "/knowledge/agents/tutor/{}/skiptest/{id}/submit",
            url_seg(tutor)
        );
        let mut r =
            (self.post(&path, &serde_json::json!({ "picks": picks }))).and_then(check_detail)?;
        Ok(r.body_mut().read_json()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(no: &str, title: &str) -> serde_json::Value {
        serde_json::json!({"key": format!("k{no}"), "no": no, "title": title, "level": "入門"})
    }

    #[test]
    fn 跳級小考_要不要考_題目_交卷() {
        let p: Plan = serde_json::from_value(serde_json::json!({
            "target": r("2-1", "現金流"), "skipped": [r("1-1", "營收"), r("1-2", "毛利"), r("1-3", "費用")],
            "test": [r("1-2", "毛利"), r("1-3", "費用")], "untested": [r("1-1", "營收")], "offer": true}))
        .unwrap();
        assert!(p.offer);
        assert_eq!(
            p.text(),
            "從 2-1 現金流 開始會跳過 3 節。可以先考一下：考 1-2 毛利、1-3 費用，每節 2 題，全對的節直接算過關。1-1 營收 沒有教材出不了題，只是跳過、不算過關。"
        );

        let q = |picked: Option<usize>, answer: Option<usize>| {
            serde_json::json!({"section": r("1-2", "毛利"), "q": "毛利是？", "choices": ["營收減成本", "營收"],
                "answer": answer, "why": "定義", "picked": picked})
        };
        let t: Test =
            serde_json::from_value(serde_json::json!({"id": 7, "phase": "queued", "ahead": 2,
            "teacher_wait": "暫停中 · 額度用完", "questions": [], "result": null}))
            .unwrap();
        assert!(t.waiting());
        assert_eq!(
            t.text(),
            "排隊等老師出題（前面還有 2 件），老師暫停中（額度用完）。"
        );

        let t: Test = serde_json::from_value(serde_json::json!({"id": 7, "phase": "ready",
            "questions": [q(None, None), q(None, None)], "tested": [r("1-2", "毛利")]}))
        .unwrap();
        assert!(!t.waiting());
        assert_eq!(t.picks(&[Some(0), None]), None, "每一題都要選");
        assert_eq!(t.picks(&[Some(0), Some(1)]), Some(vec![0, 1]));
        assert_eq!(t.picks(&[Some(0)]), None);

        let t: Test = serde_json::from_value(serde_json::json!({"id": 7, "phase": "done",
            "questions": [q(Some(0), Some(0)), q(Some(1), Some(0))],
            "result": {"passed": [r("1-3", "費用")], "failed": [r("1-2", "毛利")], "start": r("1-2", "毛利")}}))
        .unwrap();
        assert_eq!(
            t.text(),
            "過關：1-3 費用。沒過：1-2 毛利。建議從 1-2 毛利 開始（按了才會跳）。"
        );
        assert_eq!(t.questions[0].verdict().as_deref(), Some("對：定義"));
        assert_eq!(
            t.questions[1].verdict().as_deref(),
            Some("錯，正解是「營收減成本」：定義")
        );
        assert_eq!(t.result.unwrap().start.unwrap().key, "k1-2");

        let t: Test = serde_json::from_value(
            serde_json::json!({"id": 7, "phase": "failed", "error": "這次沒出成題"}),
        )
        .unwrap();
        assert_eq!(t.text(), "這次沒出成題。可以再考一次，或不考直接跳。");
        assert_eq!(
            failure(&ApiError::Refused(429, "今天問了 30 次".into())),
            "沒有送出：今天問了 30 次"
        );
    }
}
