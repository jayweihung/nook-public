//! 上課：新課綱的一堂課（content.v = 2）排成黑板的一張一張，跟網頁 colonyLesson.ts 同一套。
//! 張數和順序一定要跟網頁一樣：進度、作答都照「第幾張」存在後端（PUT progress），兩邊要能接著上。
//! 同一個子技能的題目是一個題庫，黑板上有幾個「題位」；每個題位出哪一題在作答當下決定
//! （答對 → 高一級；連錯兩題 → 降一級），出過的記在 [`State::asked`]，作答過的那一張之後不換題。

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::api::{check, check_detail, copy_limited, ApiError, Client, Result};
use crate::classroom::url_seg;
use crate::natasha::{mood_at, MoodAt};

/// GET tutor/{t}/lesson
#[derive(Debug, Clone, Deserialize)]
pub struct LessonResp {
    pub lesson: Option<TutorLesson>,
    #[serde(default)]
    pub preparing: bool,
    /// 在備的那一堂做到哪一步（大綱、示範、練習、審稿…）；空字串＝排了還沒開工
    #[serde(default)]
    pub step: Option<String>,
    #[serde(default)]
    pub pct: Option<f64>,
    /// 老師停著的那一句（AI 用量用完、被暫停）
    #[serde(default)]
    pub wait: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TutorLesson {
    pub id: i64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub content: serde_json::Value,
    #[serde(default)]
    pub finished: bool,
    #[serde(default)]
    pub section_key: Option<String>,
}

// ── content v2（網頁 LessonV2）──

#[derive(Debug, Clone, Deserialize)]
pub struct Content {
    pub v: u32,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub remedial: Option<u32>,
    pub goal: Goal,
    /// 開場圖：放在第一張（本節目標）
    #[serde(default, deserialize_with = "crate::hand::drawn")]
    pub cover: Option<Figure>,
    #[serde(default)]
    pub recap: Vec<Recap>,
    #[serde(default)]
    pub points: Vec<Point>,
    #[serde(default)]
    pub demos: Vec<Demo>,
    #[serde(default)]
    pub quiz: Vec<QuizItem>,
    #[serde(default)]
    pub drills: Vec<Drill>,
    #[serde(default)]
    pub summary: Summary,
    #[serde(default)]
    pub next: NextUp,
    #[serde(default)]
    pub own_note: Option<String>,
    /// 用到的書 → 書庫哪一本（後端 book_cards）
    #[serde(default, deserialize_with = "crate::api::lenient_one")]
    pub books: Option<HashMap<String, BookCard>>,
}

/// 書卡：只讀開書要的
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct BookCard {
    /// 書庫那本；書刪了是 null
    #[serde(default, deserialize_with = "crate::api::lenient_one")]
    pub doc_id: Option<u64>,
    #[serde(default)]
    pub title: String,
    /// pdf、epub：不在書架上的書靠它認格式（書架上的照書架）
    #[serde(default)]
    pub file_type: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Goal {
    #[serde(default)]
    pub objective: String,
    #[serde(default, rename = "where")]
    pub place: String,
    #[serde(default)]
    pub no: String,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub needs: Vec<Need>,
    #[serde(default)]
    pub at: Option<At>,
    #[serde(default)]
    pub intro: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Need {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub no: String,
    #[serde(default)]
    pub passed: Option<bool>,
}

/// 這一節在課程的哪裡（後端讀的時候補的）
#[derive(Debug, Clone, Deserialize)]
pub struct At {
    pub track: String,
    pub level: String,
    pub chapter_no: u32,
    pub chapter: String,
    pub section_no: u32,
    pub sections: u32,
    #[serde(default)]
    pub passed: u32,
    #[serde(default)]
    pub section: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Recap {
    pub ask: String,
    #[serde(default)]
    pub answer: String,
    /// 題目出自哪一節；有才收自評
    #[serde(default)]
    pub from: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Point {
    #[serde(default)]
    pub id: Option<i64>,
    pub no: i64,
    #[serde(default)]
    pub seg: i64,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub cells: Vec<Cell>,
    #[serde(default)]
    pub what: Option<String>,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub example: Option<String>,
    #[serde(default)]
    pub pitfall: Option<String>,
    /// 舊的四塊（what、why、example、pitfall）各自的語氣；有 cells 的在每一格裡
    #[serde(default, deserialize_with = "crate::api::lenient_one")]
    pub moods: Option<HashMap<String, Vec<MoodAt>>>,
    #[serde(default)]
    pub asks: Vec<AskQ>,
    #[serde(default, deserialize_with = "crate::hand::drawn")]
    pub figure: Option<Figure>,
    /// 可以轉著看的立體模型；欄位壞掉當沒有
    #[serde(default, deserialize_with = "crate::api::lenient_one")]
    pub prop: Option<Prop>,
    #[serde(default)]
    pub anim: Option<AnimIn>,
    #[serde(default)]
    pub source: Option<String>,
    /// 老師寫的黑板要點；沒有就黑板只寫標題（不從格子摘半句，同網頁）
    #[serde(default)]
    pub board: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Cell {
    pub label: String,
    #[serde(default)]
    pub body: String,
    #[serde(default, deserialize_with = "crate::api::lenient")]
    pub moods: Vec<MoodAt>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AskQ {
    pub q: String,
    #[serde(default)]
    pub kind: String,
}

/// 重點旁邊可以轉的立體模型（AI 做的，模型上沒印字，畫面要寫）：用 [`Client::lesson_prop`] 拿 GLB，what 當圖說
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Prop {
    pub url: String,
    #[serde(default)]
    pub what: Option<String>,
}

impl Prop {
    /// 模型上沒印「AI 做的」：圖說沒寫就補上
    pub fn told(&self) -> String {
        match &self.what {
            Some(w) if w.contains("AI") => w.clone(),
            Some(w) => format!("AI 做的立體模型：{w}"),
            None => "AI 做的立體模型".into(),
        }
    }
}

/// 黑板上的圖：tool 是 circuit／plot／coord… 幾種；後端算好 svg 的、結構圖的 Mermaid 原稿（[`crate::hand`] 的 drawn）直接畫，其他先寫 what 那句
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Figure {
    pub tool: String,
    #[serde(default)]
    pub svg: Option<String>,
    /// 畫好的點陣圖（tool＝paint，AI 畫的，那幾個字後端已經印在圖上）：用 [`Client::lesson_paint`] 拿，what 當圖說
    #[serde(default)]
    pub url: Option<String>,
    /// 開場圖的深度圖（同尺寸灰階，越亮越近，#1127）：有的話畫面跟著手機傾斜、滑鼠偏一點；它自己不給人看
    #[serde(default)]
    pub depth: Option<String>,
    #[serde(default)]
    pub what: Option<String>,
    /// 回答裡的圖從哪來：`book:12#p=153`、`wiki:<slug>`（[`crate::spot`]），點圖說就去那裡
    #[serde(default)]
    pub link: Option<String>,
    /// 這張講的是哪幾個零件（tool＝component，#1497）：svg 是它們的電路符號，App 另外畫可以轉的立體圖
    #[serde(skip)]
    pub parts: Vec<Piece>,
}

/// 圖裡的一個零件：名字和要標出來的部位，都只拿來查 App 自己的表（nook_draw::parts）
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Piece {
    pub id: String,
    #[serde(default)]
    pub mark: Vec<String>,
}

impl Piece {
    /// 一到四個；格式不對就整張不畫立體的，只有電路符號
    pub(crate) fn list(items: serde_json::Value) -> Vec<Self> {
        let key = |s: &String| {
            let ok = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_';
            (1..=24).contains(&s.len()) && s.bytes().all(ok)
        };
        let v: Vec<Self> = serde_json::from_value(items).unwrap_or_default();
        let ok = v.len() <= 4 && v.iter().all(|p| key(&p.id) && p.mark.iter().all(key));
        if ok {
            v
        } else {
            Vec::new()
        }
    }
}

impl Figure {
    /// 回答裡這張 App 看得到：自己畫得出來，或是拿得到原圖
    pub fn shown(&self) -> bool {
        self.svg.is_some() || self.url.as_deref().is_some_and(|u| answer_url(u).is_some())
    }
}

/// 回答裡的原圖只從這兩種網址拿：`/static/…`、自己書裡的一張圖或一頁
/// `/api/knowledge/document/<id>/figure?n=|page=`（知道頁碼時是 `n=…&page=…`；
/// 前面的 `/api` 後端可能不寫）。true：要登入
fn answer_url(url: &str) -> Option<bool> {
    let num = |s: &str| (1..=9).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    if url.starts_with("/static/") {
        return Some(false);
    }
    let (id, q) = (url.strip_prefix("/api").unwrap_or(url))
        .strip_prefix("/knowledge/document/")?
        .split_once("/figure?")?;
    let ok = match q.split_once('&') {
        Some((n, page)) => {
            n.strip_prefix("n=").is_some_and(num) && page.strip_prefix("page=").is_some_and(num)
        }
        None => q
            .strip_prefix("n=")
            .or_else(|| q.strip_prefix("page="))
            .is_some_and(num),
    };
    (num(id) && ok).then_some(true)
}

#[derive(Debug, Clone, Deserialize)]
pub struct AnimIn {
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default)]
    pub caption: Option<String>,
    #[serde(default)]
    pub src: Option<String>,
    #[serde(default)]
    pub poster: Option<String>,
}

/// 桌面播動畫那一頁（anim.html，只放一個 `<video>`）的 CSP：同影音的播放器，多准自己的樣式檔
pub const ANIM_CSP: &str = if cfg!(debug_assertions) {
    "default-src 'none'; script-src 'self'; style-src 'self'; media-src https: http://127.0.0.1:* http://localhost:*; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
} else {
    "default-src 'none'; script-src 'self'; style-src 'self'; media-src https:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
};

/// 算好、有網址的動畫（沒算好的後端給 null 或沒有 src）
#[derive(Debug, Clone, PartialEq)]
pub struct Anim {
    pub id: i64,
    pub caption: String,
    pub src: String,
    pub poster: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Demo {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub steps: Vec<String>,
    /// 每一步的語氣，跟 steps 一一對應
    #[serde(default, deserialize_with = "crate::api::lenient_one")]
    pub moods: Option<Vec<Vec<MoodAt>>>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub after: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct QuizItem {
    #[serde(default)]
    pub id: Option<i64>,
    pub q: String,
    #[serde(default)]
    pub choices: Vec<String>,
    #[serde(default)]
    pub answer: usize,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub hints: Vec<Option<String>>,
    #[serde(default)]
    pub skill: Option<String>,
    #[serde(default)]
    pub level: Option<u8>,
    #[serde(default)]
    pub after: Option<i64>,
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Drill {
    #[serde(default)]
    pub id: Option<i64>,
    /// compare（照範例做）／predict（先預測）
    #[serde(default)]
    pub kind: String,
    pub q: String,
    #[serde(default)]
    pub steps: Vec<String>,
    #[serde(default)]
    pub reveal: Option<String>,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub skill: Option<String>,
    #[serde(default)]
    pub after: Option<i64>,
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Summary {
    #[serde(default)]
    pub takeaways: Vec<String>,
    #[serde(default)]
    pub misconception: Option<String>,
    #[serde(default)]
    pub links: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct NextUp {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub reading: Vec<Reading>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Reading {
    #[serde(default)]
    pub book: String,
    #[serde(default)]
    pub chapter: String,
    #[serde(default)]
    pub key: String,
}

// ── 作答狀態（PUT progress 的 state；後端 BoardStateIn）──

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SelfGrade {
    Know,
    Hard,
    Again,
}

/// key 都是第幾張（JSON 寫成字串）
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// 選擇題選了第幾個（0–3）
    #[serde(default)]
    pub picked: BTreeMap<usize, usize>,
    /// 回顧、練習的自評
    #[serde(default)]
    pub answered: BTreeMap<usize, SelfGrade>,
    /// 那一張當時出的是題庫（content.quiz）裡的第幾題
    #[serde(default)]
    pub asked: BTreeMap<usize, usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub lesson_id: i64,
    pub slide: usize,
    #[serde(default)]
    pub state: Option<State>,
}

#[derive(Deserialize)]
struct ProgressResp {
    progress: Option<Progress>,
}

/// POST tutor/{t}/answer
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Answer {
    pub lesson_id: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recap: Option<usize>,
    pub kind: &'static str,
    pub score: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sure: Option<bool>,
}

/// POST lesson/{id}/finish
#[derive(Debug, Clone, Deserialize)]
pub struct LessonEnd {
    #[serde(default)]
    pub pending: bool,
    /// passed／remedial／weak／briefed
    #[serde(default)]
    pub result: Option<String>,
    #[serde(default)]
    pub next: Option<EndNext>,
    #[serde(default)]
    pub skills: Vec<SkillTally>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EndNext {
    #[serde(default)]
    pub section: Option<String>,
    #[serde(default)]
    pub wait: Option<String>,
    #[serde(default)]
    pub ready: bool,
    #[serde(default)]
    pub teacher_wait: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SkillTally {
    pub skill: String,
    pub ok: u32,
    pub total: u32,
    #[serde(default)]
    pub guessed: u32,
}

// ── 一張黑板 ──

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Intro,
    Recap,
    Point,
    Demo,
    Drill,
    Quiz,
    Summary,
    Next,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub label: String,
    pub text: String,
    /// 念到 text 哪裡換什麼語氣（[`mood_at`]）
    pub moods: Vec<MoodAt>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Quiz {
    pub choices: Vec<String>,
    pub answer: usize,
    pub why: Option<String>,
    /// 每個錯的選項一句提示（跟 choices 等長，對的那格 None）
    pub hints: Vec<Option<String>>,
    pub level: u8,
    /// 題庫裡的第幾題（作答時記進 State::asked）
    pub qi: usize,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Slide {
    pub kind: Kind,
    /// 黑板左上那個小標（本節目標、重點、練習・難度 2…）
    pub tag: String,
    pub head: String,
    /// 揭曉後的答案（回顧、練習）
    pub body: Option<String>,
    /// 先想再看的問題（回顧、練習）
    pub ask: Option<String>,
    /// 黑板上的要點（最多三條）
    pub bullets: Vec<String>,
    /// 講解的全文（重點的每一格、示範的每一步）：放黑板旁邊，不寫在黑板上
    pub blocks: Vec<Block>,
    /// 「第 1/2 段」
    pub seg: Option<String>,
    /// 這一堂在課程的哪裡，由長到短三種寫法（照寬度挑放得下的）
    pub place: Option<[String; 3]>,
    pub source: Option<String>,
    /// 老師條目 id（作答送 item_id）
    pub id: Option<i64>,
    pub skill: Option<String>,
    /// 揭曉後三格自評的字（左到右＝know／hard／again）
    pub labels: Option<[&'static str; 3]>,
    /// 回顧：課裡第幾題（有出處節才有，送 kind=recap）
    pub recap: Option<usize>,
    pub quiz: Option<Quiz>,
    pub asks: Vec<AskQ>,
    pub figure: Option<Figure>,
    pub prop: Option<Prop>,
    pub anim: Option<Anim>,
    /// 延伸閱讀：每條要點對到書庫哪一本（點了開）；書庫沒有的是 None
    pub books: Vec<Option<BookCard>>,
}

/// 黑板要點最多幾條、一條幾個字（後端 lesson_prompts.BOARD_MAX／BOARD_CHARS 同一組）
pub const BOARD_MAX: usize = 3;
pub const BOARD_CHARS: usize = 60;
/// 回顧的三格：跟複習卡同一組字
pub const RECAP_LABELS: [&str; 3] = ["記得", "猶豫", "不熟"];

/// 這堂課是新格式就排成一張一張；舊格式（沒有 v）、對不上的回 None（畫面請他到網頁上）
pub fn slides(l: &TutorLesson, st: &State) -> Option<Vec<Slide>> {
    let c: Content = serde_json::from_value(l.content.clone()).ok()?;
    (c.v == 2).then(|| slides_v2(&l.title, &c, st))
}

// 只在排張時暫存一次（幾十張），裝箱省不了什麼
#[allow(clippy::large_enum_variant)]
enum Deck {
    Ready(Slide),
    Slot(String, Option<String>),
}

pub fn slides_v2(lesson_title: &str, c: &Content, st: &State) -> Vec<Slide> {
    let title = if lesson_title.is_empty() {
        &c.title
    } else {
        lesson_title
    };
    // 每一張都帶著「這一堂在課程的哪裡」，翻到第幾張都看得到
    let place = c.goal.at.as_ref().map(|a| where_lines(a, title));
    let mk = |kind: Kind, tag: &str, head: &str| Slide {
        kind,
        tag: tag.into(),
        head: head.into(),
        place: place.clone(),
        ..Slide::default()
    };
    let lv = |q: &QuizItem| q.level.unwrap_or(1);
    // 題庫：同一個技能一庫（沒標技能的各自一庫）。題位數＝題庫裡有幾種難度，放在那個技能前幾題原本的位置
    let pool_key = |i: usize| match c.quiz[i].skill.as_deref() {
        Some(s) if !s.is_empty() => s.to_owned(),
        _ => format!("#{i}"),
    };
    let mut pools: HashMap<String, Vec<usize>> = HashMap::new();
    for i in 0..c.quiz.len() {
        pools.entry(pool_key(i)).or_default().push(i);
    }
    let is_slot = |i: usize| {
        let pool = &pools[&pool_key(i)];
        let kinds: HashSet<u8> = pool.iter().map(|&k| lv(&c.quiz[k])).collect();
        pool.iter().position(|&k| k == i).unwrap_or(usize::MAX) < kinds.len()
    };
    let mut segs: Vec<i64> = c.points.iter().map(|p| p.seg).collect();
    segs.sort_unstable();
    segs.dedup();
    let nos: HashSet<i64> = c.points.iter().map(|p| p.no).collect();
    let drill = |d: &Drill, seg: Option<String>| {
        let (tag, ask, labels) = if d.kind == "compare" {
            (
                "照範例做",
                "先自己做一遍，把每一步寫下來；做完再翻開，跟範例逐步比對。",
                ["每一步都有", "卡了一下", "有漏步驟"],
            )
        } else {
            (
                "先預測",
                "先想好你的判斷，再翻開看書上實際怎麼分析。",
                ["跟我想的一樣", "差一點", "不一樣"],
            )
        };
        let shown = if d.kind == "compare" {
            let s: Vec<String> = d
                .steps
                .iter()
                .enumerate()
                .map(|(k, s)| format!("{}. {s}", k + 1))
                .collect();
            Some(s.join("\n"))
        } else {
            d.reveal.clone()
        };
        let body: Vec<String> = [shown, d.why.clone()]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect();
        Slide {
            ask: Some(ask.into()),
            labels: Some(labels),
            id: d.id,
            skill: d.skill.clone(),
            source: d.source.clone(),
            seg,
            body: Some(body.join("\n\n")),
            ..mk(Kind::Drill, tag, &d.q)
        }
    };
    let demo = |d: &Demo, seg: Option<String>| Slide {
        blocks: d
            .steps
            .iter()
            .enumerate()
            .map(|(k, s)| Block {
                label: format!("步驟 {}", k + 1),
                text: s.clone(),
                moods: (d.moods.as_ref().and_then(|m| m.get(k)).cloned()).unwrap_or_default(),
            })
            .collect(),
        source: d.source.clone(),
        seg,
        ..mk(Kind::Demo, "示範", &d.title)
    };

    let mut deck: Vec<Deck> = Vec::new();
    let mut intro: Vec<String> = c.own_note.iter().cloned().collect();
    match &c.goal.at {
        Some(a) => intro.push(format!(
            "位置：{}（這一章你過關 {} 節）",
            where_lines(a, "")[0],
            a.passed
        )),
        // 後端沒給位置就不寫，不留一對空括號
        None if c.goal.place.is_empty() => {}
        None => intro.push(format!("位置：{}（{}）", c.goal.place, c.goal.no)),
    }
    if let Some(t) = &c.goal.intro {
        intro.push(format!("老師說這一章：{t}"));
    }
    if c.goal.needs.is_empty() {
        intro.push("要先會：無".into());
    }
    for n in &c.goal.needs {
        let ok = if n.passed == Some(true) {
            "過關了"
        } else {
            "還沒過關"
        };
        intro.push(format!("要先會：{} {}（{ok}）", n.no, n.title));
    }
    intro.push(format!("這一節練：{}", c.goal.skills.join("、")));
    if let Some(r) = c.remedial.filter(|&r| r > 0) {
        intro.push(format!("這堂是補課（第 {r} 次）：只練還不熟的地方"));
    }
    deck.push(Deck::Ready(Slide {
        bullets: intro,
        figure: c.cover.clone(),
        ..mk(Kind::Intro, "本節目標", &c.goal.objective)
    }));
    // 回顧：有出處節的收自評；沒有的（舊課）照舊先想再看，不收、不送
    for (k, r) in c.recap.iter().enumerate() {
        let graded = r.from.is_some();
        deck.push(Deck::Ready(Slide {
            ask: Some(r.ask.clone()),
            body: Some(r.answer.clone()),
            recap: graded.then_some(k),
            labels: graded.then_some(RECAP_LABELS),
            ..mk(Kind::Recap, "回顧", "上一節還記得嗎？")
        }));
    }
    for (si, &n) in segs.iter().enumerate() {
        // 只有一段的不寫：「第 1/1 段」沒說到什麼
        let seg = (segs.len() > 1).then(|| format!("第 {}/{} 段", si + 1, segs.len()));
        let pts: Vec<&Point> = c.points.iter().filter(|p| p.seg == n).collect();
        for p in &pts {
            deck.push(Deck::Ready(Slide {
                bullets: board_of(p),
                blocks: point_blocks(p),
                source: p.source.clone(),
                id: p.id,
                seg: seg.clone(),
                asks: p.asks.clone(),
                figure: p.figure.clone(),
                prop: p.prop.clone(),
                anim: p.anim.as_ref().and_then(anim_of),
                ..mk(Kind::Point, "重點", &p.text)
            }));
            for d in c.demos.iter().filter(|d| d.after == Some(p.no)) {
                deck.push(Deck::Ready(demo(d, seg.clone())));
            }
            for d in c.drills.iter().filter(|d| d.after == Some(p.no)) {
                deck.push(Deck::Ready(drill(d, seg.clone())));
            }
        }
        for (i, q) in c.quiz.iter().enumerate() {
            if q.after.is_some_and(|a| pts.iter().any(|p| p.no == a)) && is_slot(i) {
                deck.push(Deck::Slot(pool_key(i), seg.clone()));
            }
        }
    }
    // 沒指定位置（或指到被拿掉的重點）的：放到最後當綜合練習
    let loose = |after: Option<i64>| after.is_none_or(|a| !nos.contains(&a));
    for d in c.demos.iter().filter(|d| loose(d.after)) {
        deck.push(Deck::Ready(demo(d, None)));
    }
    for (i, q) in c.quiz.iter().enumerate() {
        if loose(q.after) && is_slot(i) {
            deck.push(Deck::Slot(pool_key(i), None));
        }
    }
    for d in c.drills.iter().filter(|d| loose(d.after)) {
        deck.push(Deck::Ready(drill(d, None)));
    }
    let mut sum = c.summary.takeaways.clone();
    if let Some(m) = &c.summary.misconception {
        sum.push(format!("別帶走的錯觀念：{m}"));
    }
    if let Some(l) = &c.summary.links {
        sum.push(format!("跟前面學過的怎麼接：{l}"));
    }
    deck.push(Deck::Ready(Slide {
        bullets: sum,
        ..mk(Kind::Summary, "小結", "這一節學到的")
    }));
    let head = match &c.next.title {
        Some(t) => format!("下一節：{t}"),
        None => "這條主題線的節都上過了".into(),
    };
    deck.push(Deck::Ready(Slide {
        bullets: c
            .next
            .reading
            .iter()
            .map(|r| format!("延伸閱讀：《{}》{}", r.book, r.chapter))
            .collect(),
        books: (c.next.reading.iter())
            .map(|r| {
                (c.books.as_ref()?.get(&r.key))
                    .filter(|b| b.doc_id.is_some())
                    .cloned()
            })
            .collect(),
        ..mk(Kind::Next, "延伸與預告", &head)
    }));

    // 題位出哪一題：作答過的照當時記下的（asked）；還沒作答的照這個技能到目前為止的答題紀錄挑難度
    let mut used: HashMap<&str, HashSet<usize>> = pools
        .iter()
        .map(|(key, pool)| {
            let u = st
                .asked
                .values()
                .filter_map(|qi| pool.iter().position(|k| k == qi))
                .collect();
            (key.as_str(), u)
        })
        .collect();
    let mut history: HashMap<&str, Vec<Asked>> = HashMap::new();
    deck.into_iter()
        .enumerate()
        .map(|(i, e)| {
            let (key, seg) = match e {
                Deck::Ready(s) => return s,
                Deck::Slot(k, seg) => (k, seg),
            };
            let pool = &pools[&key];
            let levels: Vec<u8> = pool.iter().map(|&k| lv(&c.quiz[k])).collect();
            let u = used.get_mut(key.as_str()).expect("每個題庫都有 used");
            let h = history
                .entry(pools.get_key_value(&key).expect("題庫").0)
                .or_default();
            let k = match st
                .asked
                .get(&i)
                .and_then(|qi| pool.iter().position(|k| k == qi))
            {
                Some(k) => k,
                None => {
                    let start = levels.iter().copied().min().unwrap_or(1);
                    pick_question(&levels, u, next_level(start, h)).unwrap_or(0)
                }
            };
            u.insert(k);
            let qi = pool[k];
            let q = &c.quiz[qi];
            if let Some(&p) = st.picked.get(&i) {
                h.push(Asked {
                    level: lv(q),
                    ok: p == q.answer,
                });
            }
            Slide {
                blocks: st
                    .picked
                    .get(&i)
                    .map_or_else(Vec::new, |&p| told_blocks(q, p)),
                quiz: Some(Quiz {
                    choices: q.choices.clone(),
                    answer: q.answer,
                    why: q.why.clone(),
                    hints: q.hints.clone(),
                    level: lv(q),
                    qi,
                }),
                id: q.id,
                skill: q.skill.clone(),
                source: q.source.clone(),
                seg,
                ..mk(Kind::Quiz, &format!("練習・難度 {}", lv(q)), &q.q)
            }
        })
        .collect()
}

/// 由長到短三種寫法：整條路徑｜從章開始｜只有章與節的編號（同網頁 syllabus.whereLines）
pub fn where_lines(a: &At, fallback: &str) -> [String; 3] {
    let title = a
        .section
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback);
    let sec = if title.is_empty() {
        format!("第 {} 節／共 {} 節", a.section_no, a.sections)
    } else {
        format!("第 {} 節 {title}（共 {} 節）", a.section_no, a.sections)
    };
    [
        format!(
            "{} › {} › 第 {} 章 {} › {sec}",
            a.track, a.level, a.chapter_no, a.chapter
        ),
        format!("第 {} 章 {} › {sec}", a.chapter_no, a.chapter),
        format!(
            "第 {} 章 · 第 {}／{} 節",
            a.chapter_no, a.section_no, a.sections
        ),
    ]
}

#[derive(Debug, Clone, Copy)]
pub struct Asked {
    pub level: u8,
    pub ok: bool,
}

/// 這個技能下一題的難度：答對 → 那一題的高一級；連續兩題答錯 → 降一級（錯一題先留在同一級）。夾在 1–3
pub fn next_level(start: u8, history: &[Asked]) -> u8 {
    let (mut level, mut wrong) = (start, 0);
    for h in history {
        if h.ok {
            level = (h.level + 1).min(3);
            wrong = 0;
        } else {
            wrong += 1;
            if wrong >= 2 {
                level = h.level.saturating_sub(1).max(1);
                wrong = 0;
            } else {
                level = h.level;
            }
        }
    }
    level
}

/// 題庫裡還沒出過、難度最接近 level 的那一題（一樣近取低的，再一樣取先寫的）；都出過了 → None
pub fn pick_question(levels: &[u8], used: &HashSet<usize>, level: u8) -> Option<usize> {
    let mut best: Option<usize> = None;
    for (i, &lv) in levels.iter().enumerate() {
        if used.contains(&i) {
            continue;
        }
        let d = lv.abs_diff(level);
        let better = match best {
            None => true,
            Some(b) => {
                let bd = levels[b].abs_diff(level);
                d < bd || (d == bd && lv < levels[b])
            }
        };
        if better {
            best = Some(i);
        }
    }
    best
}

/// 選擇題選了 pick 之後的講解：選錯先講那個選項哪裡不對，再講為什麼（老師念的、標的也是這幾格）
fn told_blocks(q: &QuizItem, pick: usize) -> Vec<Block> {
    let hint = (q.hints.get(pick).cloned().flatten()).filter(|_| pick != q.answer);
    let say = |label: &str, text: String| Block {
        label: label.into(),
        text,
        moods: Vec::new(),
    };
    (hint.map(|t| say("你選的這個", t)).into_iter())
        .chain(q.why.clone().map(|t| say("為什麼", t)))
        .filter(|b| !b.text.trim().is_empty())
        .collect()
}

/// 一個重點的每一格：有 cells 照它的格名，沒有就是舊的四塊
pub fn point_blocks(p: &Point) -> Vec<Block> {
    if !p.cells.is_empty() {
        return p
            .cells
            .iter()
            .map(|c| Block {
                label: c.label.clone(),
                text: c.body.clone(),
                moods: c.moods.clone(),
            })
            .collect();
    }
    [
        ("是什麼", &p.what, "what"),
        ("為什麼", &p.why, "why"),
        ("例子", &p.example, "example"),
        ("容易搞錯", &p.pitfall, "pitfall"),
    ]
    .into_iter()
    .map(|(label, t, key)| Block {
        label: label.into(),
        text: t.clone().unwrap_or_default(),
        moods: (p.moods.as_ref().and_then(|m| m.get(key)).cloned()).unwrap_or_default(),
    })
    .collect()
}

/// 黑板要點：老師寫的 board，最多三條、太長截掉
pub fn board_of(p: &Point) -> Vec<String> {
    p.board
        .iter()
        .take(BOARD_MAX)
        .map(|t| {
            if t.chars().count() > BOARD_CHARS {
                let mut s: String = t.chars().take(BOARD_CHARS - 1).collect();
                s.push('…');
                s
            } else {
                t.clone()
            }
        })
        .collect()
}

fn anim_of(a: &AnimIn) -> Option<Anim> {
    Some(Anim {
        id: a.id?,
        caption: a.caption.clone().unwrap_or_default(),
        src: a.src.clone().filter(|s| !s.is_empty())?,
        poster: a.poster.clone(),
    })
}

/// 黑板最下面那一列的段名
pub fn seg_of(k: Kind) -> &'static str {
    match k {
        Kind::Intro => "目標",
        Kind::Recap => "回顧",
        Kind::Point => "重點",
        Kind::Demo => "示範",
        Kind::Drill | Kind::Quiz => "練習",
        Kind::Summary => "小結",
        Kind::Next => "延伸",
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub label: String,
    /// 第幾張到第幾張（含 from、不含 to）
    pub from: usize,
    pub to: usize,
}

/// 每一張的段名 → 一段一段（連續同名併成一段；沒有段名的併進前一段）
pub fn segments(labels: &[&str]) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    for (k, l) in labels.iter().enumerate() {
        match out.last_mut() {
            Some(last) if l.is_empty() || *l == last.label => last.to = k + 1,
            _ => out.push(Segment {
                label: if l.is_empty() {
                    "開始".into()
                } else {
                    (*l).into()
                },
                from: k,
                to: k + 1,
            }),
        }
    }
    out
}

/// 回顧的自評 → answer 的內容：記得、猶豫送 1，不熟送 0；只帶 recap 不帶 item_id。沒有出處節的回顧 → None（不送）
pub fn recap_answer(s: &Slide, g: SelfGrade, lesson_id: i64) -> Option<Answer> {
    (s.kind == Kind::Recap).then_some(())?;
    Some(Answer {
        lesson_id,
        item_id: None,
        recap: Some(s.recap?),
        kind: "recap",
        score: u8::from(g != SelfGrade::Again),
        sure: None,
    })
}

/// 練習（照範例做、先預測）的自評 → answer（kind=recall，同一套分數）；沒有條目 id 的不送
pub fn drill_answer(s: &Slide, g: SelfGrade, lesson_id: i64) -> Option<Answer> {
    (s.kind == Kind::Drill).then_some(())?;
    Some(Answer {
        lesson_id,
        item_id: Some(s.id?),
        recap: None,
        kind: "recall",
        score: u8::from(g != SelfGrade::Again),
        sure: None,
    })
}

/// 選擇題選了 pick → answer（kind=quiz）。sure：有把握／用猜的／沒標
pub fn quiz_answer(s: &Slide, pick: usize, sure: Option<bool>, lesson_id: i64) -> Option<Answer> {
    let q = s.quiz.as_ref()?;
    Some(Answer {
        lesson_id,
        item_id: Some(s.id?),
        recap: None,
        kind: "quiz",
        score: u8::from(pick == q.answer),
        sure,
    })
}

/// 老師站在黑板前一句一句講的字幕：講解切句，表格列跳過、條列記號和粗體拿掉。選擇題選了才有講解可以講（沒選之前講解就是答案）
pub fn lecture_lines(s: &Slide) -> Vec<String> {
    lecture_marks(s).into_iter().map(|m| m.text).collect()
}

/// 字幕的一句在講解裡的哪裡（#762，講到哪句左邊講解跟著標）：第幾格（blocks）、那格第幾行（照 \n 切）、
/// 那行的位元組範圍（含粗體記號，畫的時候直接標原文）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LectureMark {
    pub block: usize,
    pub line: usize,
    pub range: std::ops::Range<usize>,
    pub text: String,
    /// 這句的語氣（[`mood_at`]）；None 是平常的臉
    pub mood: Option<String>,
}

/// 這句在講那張圖：人物轉頭看它（#1101）。中日韓英都認；「地圖」「意圖」這種不是在講圖
pub fn at_figure(said: &str) -> bool {
    let mut s = said.to_lowercase();
    for not in [
        "地圖", "意圖", "企圖", "試圖", "圖書", "圖靈", "版圖", "藍圖", "圖謀", "図書", "意図",
    ] {
        s = s.replace(not, "");
    }
    // 英文要整個字：photograph、paragraph、configure 不算；figure (it) out 是「想通」
    let words: Vec<&str> = (s.split(|c: char| !c.is_ascii_alphabetic()))
        .filter(|w| !w.is_empty())
        .collect();
    ["圖", "図", "그림", "그래프"].iter().any(|w| s.contains(w))
        || (words.iter().enumerate()).any(|(i, w)| match w.strip_suffix('s').unwrap_or(w) {
            "picture" | "diagram" | "chart" | "graph" => true,
            "figure" => !words[i + 1..].iter().take(2).any(|w| *w == "out"),
            _ => false,
        })
}

/// [`lecture_lines`] 每一句連同它在講解裡的位置，一句一個，順序相同
pub fn lecture_marks(s: &Slide) -> Vec<LectureMark> {
    let mut out = Vec::new();
    for (bi, b) in s.blocks.iter().enumerate() {
        // 下一行從 b.text 的哪裡開始
        let mut next = 0;
        for (li, raw) in b.text.split('\n').enumerate() {
            let top = next;
            next += raw.len() + 1;
            let t = raw.trim();
            if t.len() >= 2 && t.starts_with('|') && t.ends_with('|') {
                continue;
            }
            // 從原文這行的哪裡開始算句子：跳過前面的空白和條列記號
            let mut from = raw.len() - raw.trim_start().len();
            if let Some(rest) = t.strip_prefix(['-', '*']) {
                if rest.starts_with(char::is_whitespace) {
                    from += 1;
                }
            }
            let mut push = |a: usize, z: usize| {
                let text = raw[a..z].replace("**", "").trim().to_owned();
                if !text.is_empty() {
                    // 標的範圍不含頭尾空白
                    let seg = &raw[a..z];
                    let a2 = a + (seg.len() - seg.trim_start().len());
                    let z2 = z - (seg.len() - seg.trim_end().len());
                    out.push(LectureMark {
                        block: bi,
                        line: li,
                        range: a2..z2,
                        text,
                        mood: mood_at(&b.moods, &b.text, top + a2),
                    });
                }
            };
            let mut a = from;
            for (i, ch) in raw[from..].char_indices() {
                if matches!(ch, '。' | '？' | '！' | '?' | '!') {
                    let z = from + i + ch.len_utf8();
                    push(a, z);
                    a = z;
                }
            }
            push(a, raw.trim_end().len().max(a));
        }
    }
    out
}

/// 一句字幕停多久：每字 220ms，最短 2 秒、最長 8 秒
pub fn line_ms(t: &str) -> u64 {
    (t.chars().count() as u64 * 220).clamp(2000, 8000)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunKind {
    Text,
    Sub,
    Sup,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub t: String,
    pub kind: RunKind,
}

/// 下標／上標的字級是本文的幾成、往下／往上移本文字級的幾成
pub const SCRIPT_SCALE: f32 = 0.68;
pub const SUB_DROP: f32 = 0.3;
pub const SUP_RISE: f32 = 0.32;

/// 一行字 → 一般的字、下標、上標（`T_c`、`x^2`、`a_{ij}`、`10^{-3}`）。同網頁 scriptText.SCRIPT；
/// 前後黏著字母數字的底線不算（變數名、檔名）。Rust regex 沒有 lookaround，所以手寫
pub fn runs(text: &str) -> Vec<Run> {
    let c: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut plain = String::new();
    let mut i = 0;
    while i < c.len() {
        if let Some((end, arg, kind)) = script_at(&c, i) {
            plain.push(c[i]);
            out.push(Run {
                t: std::mem::take(&mut plain),
                kind: RunKind::Text,
            });
            out.push(Run { t: arg, kind });
            i = end;
        } else {
            plain.push(c[i]);
            i += 1;
        }
    }
    out.push(Run {
        t: plain,
        kind: RunKind::Text,
    });
    out.retain(|r| !r.t.is_empty());
    out
}

fn greek(ch: char) -> bool {
    ('\u{370}'..='\u{3ff}').contains(&ch)
}

/// 第 i 個字開始是不是「底字＋_或^＋參數」：回（結束位置, 參數, 種類）
fn script_at(c: &[char], i: usize) -> Option<(usize, String, RunKind)> {
    let base = c[i];
    let word = |ch: char| ch.is_ascii_alphanumeric() || ch == '_';
    let sub_ok = (base.is_ascii_alphabetic() || greek(base)) && (i == 0 || !word(c[i - 1]));
    if sub_ok && c.get(i + 1) == Some(&'_') {
        if let Some((end, arg)) = script_arg(c, i + 2, false) {
            return Some((end, arg, RunKind::Sub));
        }
    }
    let sup_ok = base.is_ascii_alphanumeric() || matches!(base, ')' | ']') || greek(base);
    if sup_ok && c.get(i + 1) == Some(&'^') {
        if let Some((end, arg)) = script_arg(c, i + 2, true) {
            return Some((end, arg, RunKind::Sup));
        }
    }
    None
}

/// `{1–12 個字}` 或 1–3 個英數（上標可以帶負號）；後面不能再黏英數（下標也不能黏 _，上標不能黏 ^）
fn script_arg(c: &[char], j: usize, sup: bool) -> Option<(usize, String)> {
    let stop = if sup { '^' } else { '_' };
    let free = |k: usize| {
        c.get(k)
            .is_none_or(|&ch| !ch.is_ascii_alphanumeric() && ch != stop)
    };
    if c.get(j) == Some(&'{') {
        let k = (j + 1..c.len()).find(|&k| matches!(c[k], '{' | '}' | '\n'))?;
        let n = k - j - 1;
        return (c[k] == '}' && (1..=12).contains(&n) && free(k + 1))
            .then(|| (k + 1, c[j + 1..k].iter().collect()));
    }
    let from = if sup && c.get(j) == Some(&'-') {
        j + 1
    } else {
        j
    };
    let end = (from..c.len())
        .find(|&k| !c[k].is_ascii_alphanumeric())
        .unwrap_or(c.len());
    ((1..=3).contains(&(end - from)) && free(end)).then(|| (end, c[j..end].iter().collect()))
}

/// 翻到最後一張時那一行：這一堂怎樣、下一堂怎樣、下一堂備好了沒（同網頁 LessonEndLine.endWords）
pub fn end_words(e: &LessonEnd) -> (String, Option<String>, bool) {
    if e.pending {
        return (
            "最後一張了 —— 老師還在判這一節過關沒（你不用等在這裡）".into(),
            None,
            false,
        );
    }
    let head = match e.result.as_deref() {
        Some("passed") => "這堂上完，這一節過關了 ✓",
        Some("remedial") => "這堂上完，這一節還沒過關（小考要答對八成）—— 下一堂再練同一節",
        Some("weak") => "這堂上完，這一節練了幾次還沒過 —— 先往下走，之後複習會再碰到",
        Some("briefed") => "簡報看完了 —— 打完這一段，到「課程」按「這段打完了」",
        _ => "這堂上完 ✓",
    }
    .to_owned();
    let Some(n) = &e.next else {
        return (head, None, false);
    };
    let Some(sec) = &n.section else {
        let next = n
            .wait
            .as_ref()
            .map(|w| format!("下一節停在 {w}，教材還沒到；到了老師會自己備"));
        return (head, next, false);
    };
    let next = if n.ready {
        format!("下一堂 {sec}：備好了")
    } else if let Some(w) = &n.teacher_wait {
        format!("下一堂 {sec}：排著等老師備 —— 老師{w}，你不用做什麼")
    } else {
        format!("下一堂 {sec}：老師在備，約十幾分鐘；備好了黑板會自己換")
    };
    (head, Some(next), n.ready)
}

/// 這一堂每個子技能對幾題（未滿八成標「還不穩」）；(字, 還不穩)
pub fn skill_words(e: &LessonEnd) -> Vec<(String, bool)> {
    if e.pending {
        return Vec::new();
    }
    e.skills
        .iter()
        .filter(|s| s.total > 0)
        .map(|s| {
            let weak = (s.ok as f32) / (s.total as f32) < 0.8;
            let mut note = Vec::new();
            if weak {
                note.push("還不穩".to_owned());
            }
            if s.guessed > 0 {
                note.push(format!("其中 {} 題是猜的", s.guessed));
            }
            let note = if note.is_empty() {
                String::new()
            } else {
                format!("（{}）", note.join("，"))
            };
            (format!("{} {}/{}{note}", s.skill, s.ok, s.total), weak)
        })
        .collect()
}

/// 黑板上的圖最多多大（後端出處頁的 svg）
const MAX_FIGURE_BYTES: u64 = 2 * 1024 * 1024;
/// 書裡的一張圖、一整頁
const MAX_BOOK_FIGURE_BYTES: u64 = 8 * 1024 * 1024;
/// 立體模型：跟後端收檔、nook_draw::avatar::prop 讀檔的上限同一組
const MAX_PROP_BYTES: u64 = 5 * 1024 * 1024;

// ── 連續天數（GET tutor/board 的 study；同網頁 colonyBoard studyOf／withToday／streakParts）──

/// 近 28 天
pub const STUDY_DAYS: usize = 28;

/// 上課的連續天數：當天翻過一張板書或答過一張複習卡就算一天（台北日期，後端算）。
/// streak 連到今天，今天還沒上就連到昨天；days 舊 → 新，最後一格是 as_of
#[derive(Debug, Clone, PartialEq)]
pub struct Study {
    pub as_of: String,
    pub streak: u32,
    pub today: bool,
    pub days: Vec<bool>,
}

/// 後端給的 study → 驗過的；舊後端沒這欄、近 28 天都沒上（null）、格式不對 → None（畫面什麼都不出）
pub fn study_of(v: &serde_json::Value) -> Option<Study> {
    let as_of = v.get("as_of")?.as_str()?;
    let b = as_of.as_bytes();
    let date = b.len() == 10
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        });
    let streak = v.get("streak")?.as_f64().filter(|n| *n >= 0.0)?;
    if !date {
        return None;
    }
    let days: Vec<bool> = (v.get("days").and_then(|d| d.as_array()))
        .map(|d| d.iter().map(|x| x.as_bool().unwrap_or(false)).collect())
        .unwrap_or_default();
    let skip = days.len().saturating_sub(STUDY_DAYS);
    Some(Study {
        as_of: as_of.to_owned(),
        streak: streak.floor() as u32,
        today: v.get("today").and_then(|t| t.as_bool()).unwrap_or(false),
        days: days[skip..].to_vec(),
    })
}

/// 台北的今天（YYYY-MM-DD），跟 as_of 比
pub fn tpe_day(unix_secs: i64) -> String {
    let (y, m, d) = crate::trend::civil((unix_secs + 8 * 3600).div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

/// 這次打開後翻過或答過（did＝那時的台北日期）：後端要下次拿才知道，先在畫面上接上今天。
/// 只在 did 跟 as_of 同一天、後端還說今天沒上時加一天
pub fn with_today(s: &Study, did: Option<&str>) -> Study {
    let mut s = s.clone();
    if did == Some(s.as_of.as_str()) && !s.today {
        s.streak += 1;
        s.today = true;
        if let Some(last) = s.days.last_mut() {
            *last = true;
        }
    }
    s
}

/// 「連續 6 天」＋今天還沒上時那句；0 天不寫
pub fn streak_parts(s: &Study) -> Option<(String, Option<&'static str>)> {
    (s.streak >= 1).then(|| {
        (
            format!("連續 {} 天", s.streak),
            (!s.today).then_some("今天翻一張就接上"),
        )
    })
}

impl Client {
    pub fn tutor_lesson(&self, tutor: &str) -> Result<LessonResp> {
        self.get_json(
            &format!("/knowledge/agents/tutor/{}/lesson", url_seg(tutor)),
            &[],
        )
    }

    pub fn lesson_progress(&self, tutor: &str) -> Result<Option<Progress>> {
        let r: ProgressResp = self.get_json(
            &format!("/knowledge/agents/tutor/{}/progress", url_seg(tutor)),
            &[],
        )?;
        Ok(r.progress)
    }

    /// 記看到第幾張和作答（後端覆寫，重送無害）
    pub fn save_lesson_progress(&self, tutor: &str, p: &Progress) -> Result<()> {
        let resp = self
            .agent()
            .put(self.url(&format!(
                "/knowledge/agents/tutor/{}/progress",
                url_seg(tutor)
            )))
            .header("Authorization", self.bearer()?)
            .send_json(p)?;
        check_detail(resp).map(drop)
    }

    pub fn lesson_answer(&self, tutor: &str, a: &Answer) -> Result<()> {
        check_detail(self.post(
            &format!("/knowledge/agents/tutor/{}/answer", url_seg(tutor)),
            a,
        )?)
        .map(drop)
    }

    /// 連續天數（tutor/board 一起回的 study；board 本身這裡不用）
    pub fn tutor_study(&self) -> Result<Option<Study>> {
        let v: serde_json::Value = self.get_json("/knowledge/agents/tutor/board", &[])?;
        Ok(v.get("study").and_then(study_of))
    }

    /// 翻到最後一張：記上完、判過關、排下一堂（會用到老師的 AI 額度）。pending＝還在判，過一會兒重送
    pub fn finish_lesson(&self, tutor: &str, lesson_id: i64) -> Result<LessonEnd> {
        let path = format!(
            "/knowledge/agents/tutor/{}/lesson/{lesson_id}/finish",
            url_seg(tutor)
        );
        let mut resp = check_detail(self.post(&path, &crate::api::empty_object())?)?;
        Ok(resp.body_mut().read_json()?)
    }

    /// 在課程地圖選一節：once＝下一堂上它；from_here＝這條線從這裡往下（會排備課）
    pub fn pick_section(&self, tutor: &str, section_key: &str, from_here: bool) -> Result<()> {
        let hex12 = section_key.len() == 12
            && section_key
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if !hex12 {
            return Err(ApiError::Parse(format!("節的 key 不對：{section_key}")));
        }
        let body = serde_json::json!({
            "section_key": section_key,
            "mode": if from_here { "from_here" } else { "once" },
        });
        let path = format!("/knowledge/agents/tutor/{}/syllabus/pick", url_seg(tutor));
        check_detail(self.post(&path, &body)?).map(drop)
    }

    /// 出處頁的圖（svg，粉筆色）；沒圖 404
    pub fn lesson_figure(&self, path: &str) -> Result<Vec<u8>> {
        let resp = check(self.get("/knowledge/agents/figure", &[("path", path.to_owned())])?)?;
        let mut out = Vec::new();
        copy_limited(resp, &mut out, MAX_FIGURE_BYTES)?;
        Ok(out)
    }

    /// 黑板上畫好的點陣圖（[`Figure::url`]）：只拿自己後端的 `/static/…`，不帶金鑰
    pub fn lesson_paint(&self, url: &str) -> Result<Vec<u8>> {
        self.own_static(url, MAX_FIGURE_BYTES)
    }

    /// 回答裡的原圖（[`Figure::url`]）。書的圖後端要當場切：還沒好（503）等一下再拿，最多三次；
    /// 沒有那張、不是圖檔是 None
    pub fn answer_figure(&self, url: &str) -> Result<Option<Vec<u8>>> {
        let mut left = 3;
        let got = loop {
            left -= 1;
            let got = match answer_url(url) {
                None => return Err(ApiError::Insecure),
                Some(false) => self.lesson_paint(url),
                // 後端寫的是它自己的路徑；對外的站上 /knowledge 直接在最上層，沒有 /api
                Some(true) => self
                    .get(url.strip_prefix("/api").unwrap_or(url), &[])
                    .and_then(|resp| {
                        let mut out = Vec::new();
                        copy_limited(resp, &mut out, MAX_BOOK_FIGURE_BYTES)?;
                        Ok(out)
                    }),
            };
            match got {
                Err(ApiError::Http(503)) if left > 0 => {
                    std::thread::sleep(std::time::Duration::from_secs(2))
                }
                Err(ApiError::Http(404)) => return Ok(None),
                got => break got?,
            }
        };
        Ok(crate::picture::raster(&got).then_some(got))
    }

    /// 立體模型（[`Prop::url`]）：跟 [`Client::lesson_paint`] 一樣只拿自己後端的，只是檔大一點
    pub fn lesson_prop(&self, url: &str) -> Result<Vec<u8>> {
        self.own_static(url, MAX_PROP_BYTES)
    }

    fn own_static(&self, url: &str, max: u64) -> Result<Vec<u8>> {
        if !url.starts_with("/static/") {
            return Err(ApiError::Insecure);
        }
        let resp = check(self.agent().get(self.url(url)).call()?)?;
        let mut out = Vec::new();
        copy_limited(resp, &mut out, max)?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const A: &str = "財經投資/價值投資/第一章";

    fn q(id: i64, skill: &str, level: u8, after: Option<i64>) -> serde_json::Value {
        json!({"id": id, "q": format!("題{id}（難度 {level}）"), "choices": ["對的", "錯一", "錯二", "錯三"], "answer": 0,
            "why": format!("因為題{id}"), "hints": [null, format!("選錯一的人通常以為…（題{id}）"), "提示二", "提示三"],
            "skill": skill, "level": level, "after": after, "source": A})
    }

    /// 網頁 lessonV2Fixture：2 段 4 個重點、1 個示範、技能甲 4 題（難度 1、1、2、3）＋技能乙 1 題、兩種練習
    fn content() -> serde_json::Value {
        let points: Vec<_> = (1..=4)
            .map(|no| json!({"id": 100 + no, "no": no, "seg": if no <= 2 { 1 } else { 2 }, "skill": "找出營收",
                "text": format!("重點{no}"), "what": format!("是什麼{no}"), "why": format!("為什麼{no}"),
                "example": format!("例子{no}"), "pitfall": format!("容易搞錯{no}"),
                "source": if no == 4 { None } else { Some(A) }, "fig": false, "anim": null}))
            .collect();
        json!({"v": 2, "section": "k1", "title": "損益表怎麼讀", "remedial": 0,
            "goal": {"objective": "說出損益表每一行在算什麼", "where": "財報分析 · 入門 · 第 1 章", "no": "1-1",
                "skills": ["找出營收", "算出毛利率"],
                "needs": [{"key": "k0", "title": "現金流量表", "no": "1-3", "passed": true},
                          {"key": "k9", "title": "複式簿記", "no": "1-0", "passed": false}]},
            "recap": [{"ask": "上一節的三張報表各看什麼？", "answer": "賺不賺、有什麼、錢流到哪。"}],
            "points": points,
            "demos": [{"no": 1, "title": "算一家公司的毛利率", "steps": ["找出營收 1200", "毛利 180 除以營收"], "source": A, "after": 2}],
            "quiz": [q(201, "找出營收", 1, Some(2)), q(202, "找出營收", 1, Some(2)), q(203, "找出營收", 2, Some(4)),
                     q(204, "找出營收", 3, None), q(205, "算出毛利率", 1, Some(4))],
            "drills": [{"id": 301, "kind": "compare", "q": "照範例算聯發科的毛利率", "steps": ["找營收", "找成本", "相除"],
                        "why": "順序不能反", "skill": "算出毛利率", "after": 2, "source": A},
                       {"id": 302, "kind": "predict", "q": "葛拉漢看到這家公司會怎麼判斷？", "reveal": "他先看盈餘的穩定性。",
                        "why": "因為…", "skill": "找出營收", "after": null, "source": A}],
            "summary": {"takeaways": ["由上往下讀", "毛利率看定價能力", "營業利益扣掉費用"], "misconception": "營收大不等於賺錢",
                        "links": "這是財報分析的第一節"},
            "next": {"title": "1-2 資產負債表", "reading": [{"book": "證券分析", "chapter": "", "key": "sa"},
                     {"book": "財報就像一本故事書", "chapter": "第 2 章", "key": "story"}]},
            "books": {"sa": {"key": "sa", "title": "證券分析", "original": "Security Analysis", "author": null, "doc_id": 31, "cover": null},
                      "story": {"key": "story", "title": "財報就像一本故事書", "original": "", "author": null, "doc_id": null, "cover": null}}})
    }

    fn lesson(patch: serde_json::Value) -> TutorLesson {
        let mut c = content();
        for (k, v) in patch.as_object().expect("patch 是物件") {
            c[k] = v.clone();
        }
        TutorLesson {
            id: 7,
            title: "損益表怎麼讀".into(),
            content: c,
            finished: false,
            section_key: None,
        }
    }

    fn deck_with(st: &State, patch: serde_json::Value) -> Vec<Slide> {
        slides(&lesson(patch), st).expect("v2")
    }

    fn deck() -> Vec<Slide> {
        deck_with(&State::default(), json!({}))
    }

    fn st(picked: &[(usize, usize)], asked: &[(usize, usize)]) -> State {
        State {
            picked: picked.iter().copied().collect(),
            asked: asked.iter().copied().collect(),
            ..State::default()
        }
    }

    fn quiz_heads(s: &[Slide]) -> Vec<String> {
        s.iter()
            .filter(|x| x.kind == Kind::Quiz)
            .map(|x| x.head.clone())
            .collect()
    }

    use Kind::*;

    #[test]
    fn 只有一段的不寫第幾段() {
        let one = json!({"v": 2, "goal": {}, "points": [{"id": 1, "no": 1, "seg": 1, "text": "營收"}, {"id": 2, "no": 2, "seg": 1, "text": "毛利"}]});
        let two = json!({"v": 2, "goal": {}, "points": [{"id": 1, "no": 1, "seg": 1, "text": "營收"}, {"id": 2, "no": 2, "seg": 2, "text": "毛利"}]});
        let segs = |v: serde_json::Value| -> Vec<Option<String>> {
            let c: Content = serde_json::from_value(v).unwrap();
            let all = slides_v2("損益表", &c, &State::default());
            (all.into_iter().filter(|s| s.kind == Point))
                .map(|s| s.seg)
                .collect()
        };
        assert_eq!(segs(one), [None, None]);
        assert_eq!(
            segs(two),
            [Some("第 1/2 段".into()), Some("第 2/2 段".into())]
        );
    }

    #[test]
    fn study_days() {
        let v = json!({"as_of": "2026-10-21", "streak": 5, "today": false, "days": vec![true; 30]});
        let s = study_of(&v).expect("study");
        assert_eq!((s.streak, s.today, s.days.len()), (5, false, STUDY_DAYS));
        assert_eq!(
            streak_parts(&s),
            Some(("連續 5 天".into(), Some("今天翻一張就接上")))
        );
        // 今天翻了一張：同一天才接上
        let t = with_today(&s, Some("2026-10-21"));
        assert_eq!((t.streak, t.today), (6, true));
        assert_eq!(streak_parts(&t), Some(("連續 6 天".into(), None)));
        assert_eq!(with_today(&s, Some("2026-10-22")), s);
        assert_eq!(with_today(&s, None), s);
        assert_eq!(with_today(&t, Some("2026-10-21")).streak, 6);
        // 壞的、null、0 天
        assert_eq!(study_of(&json!(null)), None);
        assert_eq!(study_of(&json!({"as_of": "2026/10/21", "streak": 1})), None);
        assert_eq!(
            study_of(&json!({"as_of": "2026-10-21", "streak": -1})),
            None
        );
        let zero = study_of(&json!({"as_of": "2026-10-21", "streak": 0})).expect("0 天也是 study");
        assert_eq!(streak_parts(&zero), None);
        // 台北日期：UTC 10/21 16:00 是台北 10/22 00:00
        assert_eq!(tpe_day(1_792_598_400), "2026-10-22");
        assert_eq!(tpe_day(1_792_598_400 - 1), "2026-10-21");
    }

    #[test]
    fn figure_svg_goes_through_safe_svg() {
        let mut pts = content()["points"].clone();
        pts[0]["figure"] =
            json!({"tool": "bar", "svg": "<svg><rect width=\"3\"/></svg>", "what": "長條"});
        pts[1]["figure"] =
            json!({"tool": "bar", "svg": "<svg onload=\"x()\"><rect/></svg>", "what": "壞的"});
        let s = deck_with(&State::default(), json!({ "points": pts }));
        let figs: Vec<&Figure> = s.iter().filter_map(|x| x.figure.as_ref()).collect();
        assert_eq!(figs.len(), 2);
        assert!(figs[0].svg.is_some());
        assert_eq!(figs[1].svg, None);
        assert_eq!(figs[1].what.as_deref(), Some("壞的"));
        // 結構圖只給 Mermaid 原稿：App 自己畫
        let mut pts = content()["points"].clone();
        pts[0]["figure"] = json!({"tool": "diagram", "src": "flowchart LR\n  A[指示] --> B[輸出]", "what": "流程圖"});
        let s = deck_with(&State::default(), json!({ "points": pts }));
        let f = s.iter().find_map(|x| x.figure.as_ref()).unwrap();
        assert!(
            f.svg.as_deref().is_some_and(|s| s.contains("指示")),
            "{f:?}"
        );
    }

    #[test]
    fn 畫好的圖和開場圖() {
        let url = "/static/tutor/ab.webp";
        let fig = json!({"tool": "paint", "url": url, "what": "AI 畫的示意圖：切洋蔥", "ai": true});
        let mut pts = content()["points"].clone();
        pts[0]["figure"] = fig.clone();
        let mut cover = fig.clone();
        cover["depth"] = json!("/static/tutor/ab-d.webp");
        let s = deck_with(&State::default(), json!({ "points": pts, "cover": cover }));
        assert_eq!(s[0].kind, Kind::Intro);
        let depth = s[0].figure.as_ref().and_then(|f| f.depth.as_deref());
        assert_eq!(depth, Some("/static/tutor/ab-d.webp"));
        let at: Vec<&Slide> = s.iter().filter(|x| x.figure.is_some()).collect();
        assert_eq!(at.len(), 2, "第一張和那個重點");
        for x in at {
            let f = x.figure.as_ref().unwrap();
            assert_eq!((f.url.as_deref(), &f.svg), (Some(url), &None));
        }
        // 沒有開場圖、欄位壞掉：照舊
        for cover in [json!(null), json!(3)] {
            let s = deck_with(&State::default(), json!({ "cover": cover }));
            assert!(s[0].figure.is_none());
        }
    }

    #[test]
    fn 重點的立體模型_壞掉當沒有() {
        let mut pts = content()["points"].clone();
        pts[0]["prop"] = json!({"url": "/static/tutor_anim/ab.glb", "what": "AI 做的立體模型：炒鍋", "ai": true});
        pts[1]["prop"] = json!(3);
        let s = deck_with(&State::default(), json!({ "points": pts }));
        let got: Vec<&Prop> = s.iter().filter_map(|x| x.prop.as_ref()).collect();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].url, "/static/tutor_anim/ab.glb");
        assert_eq!(got[0].told(), "AI 做的立體模型：炒鍋");
        let bare = |what: Option<&str>| Prop {
            what: what.map(Into::into),
            ..got[0].clone()
        };
        assert_eq!(bare(Some("炒鍋")).told(), "AI 做的立體模型：炒鍋");
        assert_eq!(bare(None).told(), "AI 做的立體模型");
    }

    #[test]
    fn 書裡的圖_後端給的網址去掉_api_再拿_要帶金鑰() {
        use crate::api::tests::{client, reply, serve_many};
        let (base, h) = serve_many(vec![reply("200 OK", "", b"\x89PNG\r\n\x1a\n0000")]);
        let got = client(&base).answer_figure("/api/knowledge/document/7/figure?page=153");
        assert!(got.unwrap().is_some());
        let sent = h.join().unwrap().remove(0).to_lowercase();
        assert!(
            sent.starts_with("get /knowledge/document/7/figure?page=153 "),
            "{sent}"
        );
        assert!(sent.contains("authorization"), "{sent}");
    }

    #[test]
    fn 畫好的圖只跟自己的後端拿_不帶金鑰() {
        use crate::api::tests::{client, reply, serve_many};
        let (base, h) = serve_many(vec![reply("200 OK", "", b"RIFF")]);
        let c = client(&base);
        assert_eq!(c.lesson_paint("/static/a.webp").unwrap(), b"RIFF");
        for bad in [
            "https://x.example/a.png",
            "/api/knowledge/document/7",
            "/api/api/knowledge/document/7/figure?n=1",
            "/knowledge/document/7/file?n=1",
            "/api/knowledge/document/../auth/figure?n=1",
            "/api/knowledge/document/7/figure?n=1&x=2",
            "/api/knowledge/document/7/figure?page=",
            "/api/knowledge/document/7/figure?n=1&page=",
            "/api/knowledge/document/7/figure?n=1&page=2&x=3",
            "/api/knowledge/document/7/figure?page=2&page=2",
        ] {
            assert_eq!(answer_url(bad), None, "{bad}");
        }
        for (ok, login) in [
            ("/static/a.png", false),
            ("/api/knowledge/document/7/figure?n=5042", true),
            ("/api/knowledge/document/7/figure?page=153", true),
            ("/api/knowledge/document/7/figure?n=5042&page=153", true),
            ("/knowledge/document/7/figure?n=5042&page=153", true),
        ] {
            assert_eq!(answer_url(ok), Some(login));
        }
        for bad in ["https://x.example/a.webp", "//x.example/a", "/api/a", ""] {
            assert!(
                matches!(c.lesson_paint(bad), Err(ApiError::Insecure)),
                "{bad}"
            );
        }
        let sent = h.join().unwrap().remove(0).to_lowercase();
        assert!(sent.starts_with("get /static/a.webp"), "{sent}");
        assert!(!sent.contains("authorization"), "{sent}");
    }

    #[test]
    fn order_and_fixed_count() {
        let s = deck();
        let kinds: Vec<Kind> = s.iter().map(|x| x.kind).collect();
        assert_eq!(
            kinds,
            [
                Intro, Recap, Point, Point, Demo, Drill, Quiz, Quiz, Point, Point, Quiz, Quiz,
                Drill, Summary, Next
            ]
        );
        assert_eq!(s.iter().filter(|x| x.kind == Quiz).count(), 4);
        assert_eq!(
            deck_with(&st(&[(6, 0)], &[(6, 0)]), json!({})).len(),
            s.len()
        );
    }

    #[test]
    fn intro_bullets() {
        let g = &deck()[0];
        assert_eq!(
            (g.tag.as_str(), g.head.as_str()),
            ("本節目標", "說出損益表每一行在算什麼")
        );
        assert_eq!(
            g.bullets,
            [
                "位置：財報分析 · 入門 · 第 1 章（1-1）",
                "要先會：1-3 現金流量表（過關了）",
                "要先會：1-0 複式簿記（還沒過關）",
                "這一節練：找出營收、算出毛利率"
            ]
        );
        let mut goal = content()["goal"].clone();
        goal["needs"] = json!([]);
        let r = &deck_with(&State::default(), json!({"remedial": 2, "goal": goal}))[0];
        assert_eq!(
            r.bullets,
            [
                "位置：財報分析 · 入門 · 第 1 章（1-1）",
                "要先會：無",
                "這一節練：找出營收、算出毛利率",
                "這堂是補課（第 2 次）：只練還不熟的地方"
            ]
        );
        let own = &deck_with(
            &State::default(),
            json!({"own_note": "這一節沒有教材，內容是老師自己的補充"}),
        )[0];
        assert_eq!(own.bullets[0], "這一節沒有教材，內容是老師自己的補充");
    }

    #[test]
    fn place_on_every_slide() {
        let at = json!({"track": "財報分析", "level": "入門", "chapter_no": 1, "chapter": "三張報表", "section_no": 1,
            "sections": 3, "passed": 2});
        let mut goal = content()["goal"].clone();
        goal["at"] = at.clone();
        goal["intro"] = json!("先認得三張表各在講什麼。");
        let s = deck_with(&State::default(), json!({"goal": goal}));
        assert_eq!(
            s[0].bullets[..2],
            [
                "位置：財報分析 › 入門 › 第 1 章 三張報表 › 第 1 節／共 3 節（這一章你過關 2 節）",
                "老師說這一章：先認得三張表各在講什麼。"
            ]
        );
        assert!(s.iter().all(|x| x.place.as_ref().is_some_and(|p| p[0]
            == "財報分析 › 入門 › 第 1 章 三張報表 › 第 1 節 損益表怎麼讀（共 3 節）"
            && p[2] == "第 1 章 · 第 1／3 節")));
        assert!(deck().iter().all(|x| x.place.is_none()));
    }

    #[test]
    fn at_figure_only_when_the_picture_is_meant() {
        for yes in [
            "看這張圖，左邊是電容",
            "圖上的紅線往下掉",
            "Look at the diagram on the left.",
            "這個chart的左邊，見前一段 paragraph",
            "Both charts rise.",
            "The figure shows it, then we work out the slope.",
            "この図を見て",
            "그림을 보세요",
        ] {
            assert!(at_figure(yes), "{yes}");
        }
        for no in [
            "先打開地圖",
            "作者的意圖是什麼",
            "去圖書館借",
            "Read the next paragraph.",
            "Configure it first.",
            "She took a photograph of the geography class.",
            "Let's figure it out.",
            "She figures out why.",
            "Try to figure this out first.",
            "電壓慢慢爬上去",
            "",
        ] {
            assert!(!at_figure(no), "{no}");
        }
    }

    #[test]
    fn recap_point_demo() {
        let s = deck();
        assert_eq!(s[1].ask.as_deref(), Some("上一節的三張報表各看什麼？"));
        assert_eq!(s[1].body.as_deref(), Some("賺不賺、有什麼、錢流到哪。"));
        assert_eq!((s[1].recap, s[1].labels), (None, None));
        assert_eq!(
            (s[2].head.as_str(), s[2].id, s[2].seg.as_deref()),
            ("重點1", Some(101), Some("第 1/2 段"))
        );
        assert_eq!(s[2].source.as_deref(), Some(A));
        let labels: Vec<&str> = s[2].blocks.iter().map(|b| b.label.as_str()).collect();
        assert_eq!(labels, ["是什麼", "為什麼", "例子", "容易搞錯"]);
        assert_eq!(s[2].blocks[0].text, "是什麼1");
        assert_eq!(
            (s[4].kind, s[4].head.as_str()),
            (Demo, "算一家公司的毛利率")
        );
        assert_eq!(
            s[4].blocks[1],
            Block {
                label: "步驟 2".into(),
                text: "毛利 180 除以營收".into(),
                moods: Vec::new(),
            }
        );
        assert_eq!(
            (
                s[9].head.as_str(),
                s[9].source.as_deref(),
                s[9].seg.as_deref()
            ),
            ("重點4", None, Some("第 2/2 段"))
        );
    }

    #[test]
    fn cells_replace_four_blocks() {
        let mut pts = content()["points"].clone();
        pts[0]["cells"] = json!([{"label": "這一課要能做到的事", "body": "叫店員、點兩樣菜"}, {"label": "例句", "body": "1. 비빔밥 하나 주세요.",
            "moods": [{"at": 0, "mood": "curious"}]}]);
        pts[1]["moods"] = json!({"why": [{"at": 0, "mood": "emphasis"}]});
        let s = deck_with(&State::default(), json!({"points": pts}));
        assert_eq!(
            s[2].blocks[1],
            Block {
                label: "例句".into(),
                text: "1. 비빔밥 하나 주세요.".into(),
                moods: serde_json::from_value(json!([{"at": 0, "mood": "curious"}])).unwrap(),
            }
        );
        assert_eq!(s[3].blocks.len(), 4);
        assert!(s[3].blocks[0].moods.is_empty());
        assert_eq!(s[3].blocks[1].moods[0].mood.as_deref(), Some("emphasis"));
        assert_eq!(
            s.iter().map(|x| x.kind).collect::<Vec<_>>(),
            deck().iter().map(|x| x.kind).collect::<Vec<_>>()
        );
    }

    #[test]
    fn 示範的語氣_照第幾步對() {
        let mut demos = content()["demos"].clone();
        demos[0]["moods"] = json!([[], [{"at": 0, "mood": "curious"}]]);
        let s = deck_with(&State::default(), json!({"demos": demos}));
        let feels: Vec<_> = lecture_marks(&s[4]).into_iter().map(|m| m.mood).collect();
        assert_eq!(s[4].kind, Demo);
        assert!(s[4].blocks[0].moods.is_empty());
        assert_eq!(s[4].blocks[1].moods.len(), 1);
        assert_eq!(feels.last().cloned().flatten().as_deref(), Some("curious"));
        assert_eq!(feels.iter().flatten().count(), 1);
    }

    #[test]
    fn drills() {
        let s = deck();
        assert_eq!(
            (s[5].tag.as_str(), s[5].id, s[5].labels),
            (
                "照範例做",
                Some(301),
                Some(["每一步都有", "卡了一下", "有漏步驟"])
            )
        );
        assert!(s[5]
            .ask
            .as_deref()
            .is_some_and(|a| a.contains("先自己做一遍")));
        assert_eq!(
            s[5].body.as_deref(),
            Some("1. 找營收\n2. 找成本\n3. 相除\n\n順序不能反")
        );
        assert_eq!((s[12].tag.as_str(), s[12].id), ("先預測", Some(302)));
        assert_eq!(s[12].body.as_deref(), Some("他先看盈餘的穩定性。\n\n因為…"));
    }

    #[test]
    fn summary_and_next() {
        let s = deck();
        let n = s.len();
        assert_eq!(
            s[n - 2].bullets,
            [
                "由上往下讀",
                "毛利率看定價能力",
                "營業利益扣掉費用",
                "別帶走的錯觀念：營收大不等於賺錢",
                "跟前面學過的怎麼接：這是財報分析的第一節"
            ]
        );
        assert_eq!(s[n - 1].head, "下一節：1-2 資產負債表");
        assert_eq!(
            s[n - 1].bullets,
            [
                "延伸閱讀：《證券分析》",
                "延伸閱讀：《財報就像一本故事書》第 2 章"
            ]
        );
        // 書卡有書號的點得開；書刪了（doc_id 是 null）、沒有書卡的只寫字
        let sa = BookCard {
            doc_id: Some(31),
            title: "證券分析".into(),
            file_type: None,
        };
        assert_eq!(s[n - 1].books, [Some(sa), None]);
        let odd = deck_with(&State::default(), json!({"books": ["壞的"]}));
        assert_eq!(odd.last().map(|x| x.books.clone()), Some(vec![None, None]));
        let e = deck_with(
            &State::default(),
            json!({"next": {"title": null, "reading": []}}),
        );
        assert_eq!(
            e.last().map(|x| x.head.as_str()),
            Some("這條主題線的節都上過了")
        );
    }

    #[test]
    fn quiz_slides_easy_first() {
        let s = deck();
        let quiz: Vec<&Slide> = s.iter().filter(|x| x.kind == Quiz).collect();
        let tags: Vec<String> = quiz
            .iter()
            .map(|x| format!("{}:{}", x.tag, x.head))
            .collect();
        assert_eq!(
            tags,
            [
                "練習・難度 1:題201（難度 1）",
                "練習・難度 1:題202（難度 1）",
                "練習・難度 2:題203（難度 2）",
                "練習・難度 1:題205（難度 1）"
            ]
        );
        let q0 = quiz[0].quiz.as_ref().expect("選擇題");
        assert_eq!(
            (q0.answer, q0.level, q0.qi, quiz[0].id),
            (0, 1, 0, Some(201))
        );
        assert_eq!(q0.hints[0], None);
        assert_eq!(q0.hints[1].as_deref(), Some("選錯一的人通常以為…（題201）"));
    }

    #[test]
    fn orphans_go_last() {
        let c = content();
        let mut demo = c["demos"].clone();
        demo[0]["after"] = json!(9);
        let mut quiz = c["quiz"].clone();
        quiz[4]["after"] = json!(9);
        let s = deck_with(&State::default(), json!({"demos": demo, "quiz": quiz}));
        assert_eq!(
            s.iter().map(|x| x.kind).collect::<Vec<_>>(),
            [
                Intro, Recap, Point, Point, Drill, Quiz, Quiz, Point, Point, Quiz, Demo, Quiz,
                Drill, Summary, Next
            ]
        );
        assert_eq!(s[11].head, "題205（難度 1）");
    }

    #[test]
    fn old_format_is_none() {
        let old = TutorLesson {
            id: 1,
            title: "舊課".into(),
            content: json!({"title": "舊課", "quiz": [], "points": [{"text": "重點"}]}),
            finished: false,
            section_key: None,
        };
        assert!(slides(&old, &State::default()).is_none());
    }

    #[test]
    fn next_level_rules() {
        let a = |level, ok| Asked { level, ok };
        assert_eq!(next_level(1, &[]), 1);
        assert_eq!(next_level(1, &[a(1, true)]), 2);
        assert_eq!(next_level(1, &[a(1, true), a(2, true), a(3, true)]), 3);
        assert_eq!(next_level(1, &[a(2, false)]), 2);
        assert_eq!(next_level(1, &[a(2, false), a(2, false)]), 1);
        assert_eq!(next_level(1, &[a(2, false), a(2, false), a(1, true)]), 2);
        assert_eq!(next_level(1, &[a(1, false), a(1, false)]), 1);
        assert_eq!(next_level(1, &[a(2, false), a(2, true), a(3, false)]), 3);
    }

    #[test]
    fn pick_question_rules() {
        let u = |v: &[usize]| v.iter().copied().collect::<HashSet<usize>>();
        assert_eq!(pick_question(&[1, 1, 2, 3], &u(&[]), 1), Some(0));
        assert_eq!(pick_question(&[1, 1, 2, 3], &u(&[0]), 2), Some(2));
        assert_eq!(pick_question(&[1, 1, 2, 3], &u(&[0, 2]), 2), Some(1));
        assert_eq!(pick_question(&[1, 3], &u(&[0, 1]), 2), None);
        assert_eq!(pick_question(&[3, 1], &u(&[]), 2), Some(1));
    }

    #[test]
    fn adaptive_slots() {
        let none = json!({});
        assert_eq!(
            quiz_heads(&deck_with(&st(&[(6, 0)], &[(6, 0)]), none.clone())),
            [
                "題201（難度 1）",
                "題203（難度 2）",
                "題202（難度 1）",
                "題205（難度 1）"
            ]
        );
        assert_eq!(
            quiz_heads(&deck_with(
                &st(&[(6, 0), (7, 0)], &[(6, 0), (7, 2)]),
                none.clone()
            )),
            [
                "題201（難度 1）",
                "題203（難度 2）",
                "題204（難度 3）",
                "題205（難度 1）"
            ]
        );
        assert_eq!(
            quiz_heads(&deck_with(&st(&[(6, 1)], &[(6, 0)]), none.clone()))[..2],
            ["題201（難度 1）", "題202（難度 1）"]
        );
        assert_eq!(
            quiz_heads(&deck_with(
                &st(&[(6, 1), (7, 2)], &[(6, 0), (7, 1)]),
                none.clone()
            )),
            [
                "題201（難度 1）",
                "題202（難度 1）",
                "題203（難度 2）",
                "題205（難度 1）"
            ]
        );
        // 作答過的那一張永遠是當時出的那一題
        let s = deck_with(&st(&[(7, 3), (6, 0)], &[(7, 1), (6, 0)]), none.clone());
        assert_eq!(quiz_heads(&s)[..2], ["題201（難度 1）", "題202（難度 1）"]);
        let ids: HashSet<Option<i64>> = s.iter().filter(|x| x.kind == Quiz).map(|x| x.id).collect();
        assert_eq!(ids.len(), 4);
        assert_eq!(
            quiz_heads(&deck_with(
                &st(&[(10, 0), (6, 0)], &[(10, 2), (6, 0)]),
                none
            )),
            [
                "題201（難度 1）",
                "題202（難度 1）",
                "題203（難度 2）",
                "題205（難度 1）"
            ]
        );
    }

    #[test]
    fn board_clip() {
        let long = "分句之間用逗號，意思說完的地方才用句號，這一句超過黑板一行".repeat(3);
        let p: super::Point =
            serde_json::from_value(json!({"no": 1, "board": ["短", long, "三", "第四條"]}))
                .expect("point");
        let got = board_of(&p);
        assert_eq!(got.len(), 3);
        assert_eq!(got[1].chars().count(), BOARD_CHARS);
        assert!(got[1].ends_with('…'));
        assert!(board_of(&serde_json::from_value(json!({"no": 1})).expect("point")).is_empty());
    }

    #[test]
    fn segment_bar() {
        let labels = [
            "目標", "回顧", "重點", "重點", "", "示範", "練習", "練習", "小結",
        ];
        let got: Vec<String> = segments(&labels)
            .iter()
            .map(|x| format!("{}{}-{}", x.label, x.from, x.to))
            .collect();
        assert_eq!(
            got,
            [
                "目標0-1",
                "回顧1-2",
                "重點2-5",
                "示範5-6",
                "練習6-8",
                "小結8-9"
            ]
        );
    }

    #[test]
    fn recap_grading() {
        let recap = json!([{"ask": "三張報表各看什麼？", "answer": "賺不賺", "from": "k0"}, {"ask": "現金流量表分哪三段？", "answer": "營業"}]);
        let s = deck_with(&State::default(), json!({"recap": recap}));
        assert_eq!((s[1].recap, s[1].labels), (Some(0), Some(RECAP_LABELS)));
        assert_eq!((s[2].recap, s[2].labels), (None, None));
        let a = recap_answer(&s[1], SelfGrade::Hard, 7).expect("送");
        assert_eq!(
            serde_json::to_value(&a).expect("json"),
            json!({"lesson_id": 7, "recap": 0, "kind": "recap", "score": 1})
        );
        assert_eq!(
            recap_answer(&s[1], SelfGrade::Again, 7).map(|a| a.score),
            Some(0)
        );
        assert!(recap_answer(&s[2], SelfGrade::Know, 7).is_none());
        assert!(recap_answer(&s[3], SelfGrade::Know, 7).is_none());
        let t = deck_with(
            &State::default(),
            json!({"recap": [{"ask": "甲", "answer": "a"}, {"ask": "乙", "answer": "b", "from": "k0"}]}),
        );
        assert_eq!(t[2].recap, Some(1));
    }

    #[test]
    fn quiz_and_drill_answers() {
        let s = deck();
        let a = quiz_answer(&s[6], 0, Some(false), 7).expect("送");
        assert_eq!(
            serde_json::to_value(&a).expect("json"),
            json!({"lesson_id": 7, "item_id": 201, "kind": "quiz", "score": 1, "sure": false})
        );
        assert_eq!(quiz_answer(&s[6], 2, None, 7).map(|a| a.score), Some(0));
        assert_eq!(
            drill_answer(&s[5], SelfGrade::Hard, 7).map(|a| (a.kind, a.item_id, a.score)),
            Some(("recall", Some(301), 1))
        );
        assert!(drill_answer(&s[6], SelfGrade::Hard, 7).is_none());
    }

    #[test]
    fn state_json_round_trip() {
        let s = State {
            answered: [(5, SelfGrade::Hard)].into(),
            ..st(&[(6, 1)], &[(6, 0)])
        };
        let v = serde_json::to_value(&s).expect("json");
        assert_eq!(
            v,
            json!({"picked": {"6": 1}, "answered": {"5": "hard"}, "asked": {"6": 0}})
        );
        assert_eq!(serde_json::from_value::<State>(v).expect("讀回"), s);
    }

    #[test]
    fn script_runs() {
        let r = |t: &str| {
            runs(t)
                .into_iter()
                .map(|x| (x.t, x.kind))
                .collect::<Vec<_>>()
        };
        use RunKind::*;
        assert_eq!(
            r("週期 T_c 與 f^2"),
            [
                ("週期 T".into(), Text),
                ("c".into(), Sub),
                (" 與 f".into(), Text),
                ("2".into(), Sup)
            ]
        );
        assert_eq!(
            r("a_{ij} + x^{-1}"),
            [
                ("a".into(), Text),
                ("ij".into(), Sub),
                (" + x".into(), Text),
                ("-1".into(), Sup)
            ]
        );
        assert_eq!(
            r("clk_out、my_var_name 不是下標"),
            [("clk_out、my_var_name 不是下標".into(), Text)]
        );
        assert_eq!(
            r("10^{-3} 和 (x+3)^2"),
            [
                ("10".into(), Text),
                ("-3".into(), Sup),
                (" 和 (x+3)".into(), Text),
                ("2".into(), Sup)
            ]
        );
        assert_eq!(r("V_{dd}"), [("V".into(), Text), ("dd".into(), Sub)]);
        assert_eq!(
            r("gross_margin read_only_x __init__ x_1234"),
            [("gross_margin read_only_x __init__ x_1234".into(), Text)]
        );
        assert_eq!(r("10^-3"), [("10".into(), Text), ("-3".into(), Sup)]);
        assert!(runs("").is_empty());
    }

    #[test]
    fn lecture() {
        let s = |text: &str| Slide {
            blocks: vec![Block {
                label: "a".into(),
                text: text.into(),
                moods: Vec::new(),
            }],
            ..Slide::default()
        };
        assert_eq!(
            lecture_lines(&s("第一句。第二句？第三句！")),
            ["第一句。", "第二句？", "第三句！"]
        );
        assert_eq!(
            lecture_lines(&s(
                "先看問題：\n- 第一點**重要**\n| 甲 | 乙 |\n|---|---|\n最後一句。"
            )),
            ["先看問題：", "第一點重要", "最後一句。"]
        );
        assert!(lecture_lines(&Slide::default()).is_empty());
        // 每句在講解的哪格、哪行、哪幾個字（左邊講解照這個標）
        let two = Slide {
            blocks: vec![
                Block {
                    label: "a".into(),
                    text: "甲。 乙！".into(),
                    moods: Vec::new(),
                },
                Block {
                    label: "b".into(),
                    text: "  - **丙** 丁\n| x |\n戊".into(),
                    // 第 6 個字是「丙」，第 18 個字是「戊」
                    moods: serde_json::from_value(
                        json!([{"at": 6, "mood": "happy"}, {"at": 18, "mood": "thinking"}]),
                    )
                    .unwrap(),
                },
            ],
            ..Slide::default()
        };
        let m = lecture_marks(&two);
        let at: Vec<_> = m
            .iter()
            .map(|m| {
                (
                    m.block,
                    m.line,
                    &two.blocks[m.block].text.split('\n').nth(m.line).unwrap()[m.range.clone()],
                    m.text.as_str(),
                )
            })
            .collect();
        assert_eq!(
            at,
            [
                (0, 0, "甲。", "甲。"),
                (0, 0, "乙！", "乙！"),
                (1, 0, "**丙** 丁", "丙 丁"),
                (1, 2, "戊", "戊")
            ]
        );
        // mutation：位置只算這一行的、把 byte 當字數 → 紅
        let feel: Vec<_> = m.iter().map(|m| m.mood.as_deref()).collect();
        assert_eq!(feel, [None, None, Some("happy"), Some("thinking")]);
        // 選擇題：沒選之前沒得講，選了講那個選項的提示和為什麼
        assert!(lecture_lines(&deck()[6]).is_empty());
        assert_eq!(
            (
                line_ms("短"),
                line_ms(&"字".repeat(20)),
                line_ms(&"字".repeat(99))
            ),
            (2000, 4400, 8000)
        );
    }

    #[test]
    fn end_line() {
        let e: LessonEnd = serde_json::from_value(json!({"advanced": true, "pending": false, "result": "passed",
            "next": {"track": "財報分析", "section": "2-3 現金流量表", "wait": null, "ready": false, "teacher_wait": null},
            "skills": [{"skill": "找出數字", "ok": 1, "total": 3, "guessed": 1}, {"skill": "空", "ok": 0, "total": 0}]}))
        .expect("finish");
        let (head, next, ready) = end_words(&e);
        assert_eq!(head, "這堂上完，這一節過關了 ✓");
        assert_eq!(
            next.as_deref(),
            Some("下一堂 2-3 現金流量表：老師在備，約十幾分鐘；備好了黑板會自己換")
        );
        assert!(!ready);
        assert_eq!(
            skill_words(&e),
            [("找出數字 1/3（還不穩，其中 1 題是猜的）".to_owned(), true)]
        );
        let p: LessonEnd =
            serde_json::from_value(json!({"pending": true, "skills": []})).expect("pending");
        assert!(end_words(&p).0.starts_with("最後一張了"));
    }
}
