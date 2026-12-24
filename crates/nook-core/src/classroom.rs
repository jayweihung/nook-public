//! 教室（網頁拿掉前的 OfficeClass：課程選單、課程畫面的課綱和課程地圖）：名冊、課程、進行中、課綱。
//! 打網頁同一組 `/knowledge/agents/tutor/…`（只讀、只有自己的）；字句都是後端寫好的，這裡只收、只排地圖。
//! 地圖照網頁 syllabusGraph.ts：一格一章、一排一條主題線、一欄一個程度，線是課綱寫的「要先學」。桌面和 Android 共用。

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::api::{check_detail, ApiError, Client, Result};

/// 一位老師在畫面上的樣子（`/tutor/roster` 的 tutors）
#[derive(Debug, Clone, Deserialize)]
pub struct Tutor {
    pub topic: String,
    #[serde(default)]
    pub emoji: String,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub college: String,
    /// 有排好的草稿在等站長核可
    #[serde(default)]
    pub draft: bool,
}

/// 一個學院；order 是院內老師的順序（學院由西到東）
#[derive(Debug, Clone, Deserialize)]
pub struct College {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub emoji: String,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub order: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Roster {
    pub tutors: HashMap<String, Tutor>,
    #[serde(default)]
    pub colleges: Vec<College>,
}

impl Roster {
    /// 照學院、院內順序排的老師；名冊有、學院沒列到的放最後（照名字排，不會每次換位置）
    pub fn ordered(&self) -> Vec<&str> {
        let mut out: Vec<&str> = (self.colleges.iter())
            .flat_map(|c| c.order.iter().map(String::as_str))
            .filter(|t| self.tutors.contains_key(*t))
            .collect();
        let seen: HashSet<&str> = out.iter().copied().collect();
        let mut rest: Vec<&str> = (self.tutors.keys().map(String::as_str))
            .filter(|t| !seen.contains(t))
            .collect();
        rest.sort_unstable();
        out.extend(rest);
        out
    }

    /// 教室首頁「全部核可」上面那一句；不到兩科就沒有（那位老師底下自己核可就好）
    pub fn drafts_line(&self) -> Option<String> {
        let n = self.tutors.values().filter(|t| t.draft).count();
        (n > 1).then(|| format!("{n} 科課綱等你核可"))
    }
}

/// 一節的參照（下一節、停著等教材的那一節）
#[derive(Debug, Clone, Deserialize)]
pub struct SectionRef {
    pub key: String,
    pub title: String,
    #[serde(default)]
    pub no: String,
}

/// 小地圖的一格：一章、幾節、過關幾節
#[derive(Debug, Clone, Deserialize)]
pub struct MiniChapter {
    pub title: String,
    #[serde(default)]
    pub level: String,
    pub n: u32,
    pub done: u32,
}

/// 卡上「要不要你動手」那一行
#[derive(Debug, Clone, Deserialize)]
pub struct TodoLine {
    pub text: String,
    #[serde(default)]
    pub tone: String,
}

/// 一條主題線（`/tutor/courses` 的 tracks）；句子都是後端寫好的
#[derive(Debug, Clone, Deserialize)]
pub struct Track {
    pub title: String,
    #[serde(default)]
    pub level: Option<String>,
    #[serde(default)]
    pub passed: u32,
    #[serde(default)]
    pub total: u32,
    #[serde(default)]
    pub next: Option<SectionRef>,
    /// ready、preparing、cold、gap、done
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub status_text: String,
    #[serde(default)]
    pub needs_text: Option<String>,
    #[serde(default)]
    pub step_text: Option<String>,
    #[serde(default)]
    pub pct: Option<f64>,
    #[serde(default)]
    pub todo_line: Option<TodoLine>,
    #[serde(default)]
    pub updated_text: Option<String>,
    #[serde(default)]
    pub chapters: Vec<MiniChapter>,
    /// 你現在在的那一章
    #[serde(default)]
    pub at: Option<String>,
    #[serde(default)]
    pub last_at: Option<String>,
}

/// 一位老師的課（只有核可了新課綱的老師才有）
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Course {
    #[serde(default)]
    pub current: Option<String>,
    #[serde(default)]
    pub tracks: Vec<Track>,
    /// 這位老師停著的那一句；照常是 None
    #[serde(default)]
    pub teacher_wait: Option<String>,
}

/// 「進行中」的一列：哪位老師的哪一條線、那位老師今天到期幾張複習卡
#[derive(Debug, Clone, Deserialize)]
pub struct MineRow {
    pub tutor: String,
    pub track: String,
    #[serde(default)]
    pub due: u32,
}

/// 課綱的一節
#[derive(Debug, Clone, Deserialize)]
pub struct Section {
    pub key: String,
    pub title: String,
    #[serde(default)]
    pub pages: Vec<String>,
    /// 要先會的節（key）
    #[serde(default)]
    pub needs: Vec<String>,
}

/// 「要先學」：別條線（沒寫是同一條）的哪一章
#[derive(Debug, Clone, Deserialize)]
pub struct ChapterReq {
    #[serde(default)]
    pub track: Option<String>,
    pub chapter: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Chapter {
    pub title: String,
    #[serde(default)]
    pub book: String,
    #[serde(default)]
    pub requires: Vec<ChapterReq>,
    #[serde(default)]
    pub sections: Vec<Section>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Level {
    pub name: String,
    #[serde(default)]
    pub chapters: Vec<Chapter>,
}

/// 主題線要先學的：別條線（tutor 有寫是別位老師的，地圖不畫）的某個程度
#[derive(Debug, Clone, Deserialize)]
pub struct TrackReq {
    #[serde(default)]
    pub tutor: Option<String>,
    pub track: String,
    pub level: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SyllabusTrack {
    pub title: String,
    #[serde(default)]
    pub requires: Vec<TrackReq>,
    #[serde(default)]
    pub levels: Vec<Level>,
}

/// 參考書：書在哪（wiki、library、none）
#[derive(Debug, Clone, Deserialize)]
pub struct Book {
    pub title: String,
    #[serde(default)]
    pub status: String,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct SectionState {
    #[serde(default)]
    pub passed: bool,
}

/// 老師的話：`主題線|章` → 這一章的簡短介紹
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Guide {
    #[serde(default)]
    pub intro: HashMap<String, String>,
    /// 介紹寫到哪了（舊後端沒有）
    #[serde(default)]
    pub state: Option<GuideState>,
}

/// 每一章的簡短介紹寫到哪（後端 syllabus_guide.state）
#[derive(Debug, Clone, Default, Deserialize)]
pub struct GuideState {
    #[serde(default)]
    total: usize,
    #[serde(default)]
    written: usize,
    #[serde(default)]
    missing: usize,
    /// 寫出來、沒通過檢查的（不顯示）
    #[serde(default)]
    dropped: usize,
    /// 現在的建議還沒照最新的進度寫
    #[serde(default)]
    advice_stale: bool,
    #[serde(default)]
    running: bool,
}

/// 「為什麼要先學」寫到哪（後端 syllabus_why.state＋老師停著的那一句）
#[derive(Debug, Clone, Default, Deserialize)]
pub struct WhyState {
    #[serde(default)]
    total: usize,
    #[serde(default)]
    written: usize,
    #[serde(default)]
    missing: usize,
    #[serde(default)]
    running: bool,
    #[serde(default)]
    stopped: Option<String>,
}

/// 「請老師寫」送哪一支：理由還沒寫完先寫理由（後端寫完會自己接著寫介紹）；都有了就寫介紹與建議
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Write {
    Why,
    Guide,
}

impl Write {
    pub fn name(self) -> &'static str {
        match self {
            Write::Why => "why",
            Write::Guide => "guide",
        }
    }
}

pub const WRITE_LABEL: &str = "請老師寫（約十分鐘，會用到模型額度）";

/// 「老師的說明」那一塊（同網頁 WhyStatus）：幾句話，和要不要給「請老師寫」
pub struct TeacherWords {
    pub lines: Vec<String>,
    pub ask: Option<Write>,
}

/// 現行課綱（`/tutor/{t}/syllabus` 的 active）；只收地圖用得到的
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Active {
    #[serde(default)]
    pub tracks: Vec<SyllabusTrack>,
    #[serde(default)]
    pub books: Vec<Book>,
    #[serde(default)]
    pub state: HashMap<String, SectionState>,
    /// 每一節的教材狀態（後端 gaps.fill）
    #[serde(default)]
    pub fill: HashMap<String, String>,
    /// 下一堂是哪一節
    #[serde(default)]
    pub target: Option<String>,
    /// 老師替一對先修寫的「為什麼要先學」：`主題線|章>主題線|章` → 一句話
    #[serde(default)]
    pub why: Option<HashMap<String, String>>,
    #[serde(default)]
    pub guide: Option<Guide>,
    /// 「為什麼要先學」寫到哪（舊後端沒有）
    #[serde(default)]
    pub why_state: Option<WhyState>,
    /// 內容太淺的節各卡在哪一步（後端 refine_reread.status）
    #[serde(default)]
    pub thin: HashMap<String, Thin>,
    /// 還沒上完的那一堂備到哪：ready、preparing
    #[serde(default)]
    pub prepared: HashMap<String, String>,
    /// 備好、已經開始上的節（重備前要先說會從頭來）
    #[serde(default)]
    pub started: Vec<String>,
    /// 備好之後教材又更新了的節
    #[serde(default)]
    pub outdated: Vec<String>,
    /// 每一節最新那堂課的備課紀錄（只看還留著幾個問題）
    #[serde(default)]
    pub review: HashMap<String, Review>,
    /// 這份是草稿：只能看，不能選節來上
    #[serde(skip)]
    pub preview: bool,
}

/// 內容太淺的一節卡在哪（同網頁 ThinInfo）：queued 已排重讀｜proposed 章挑好了、等你按開始｜go 明天早上排｜capped 這週名額用完｜
/// cancelled 你取消過｜busy 那本書正在整理｜no_book 書不在書庫｜resource、nochapter 這本書補不了｜web、webmiss 遊戲去 game8 查
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Thin {
    #[serde(default)]
    pub state: String,
    /// proposed、web 還沒按：等你按「開始」的那一件整理（`/knowledge/wiki/queue/{id}/start`）
    #[serde(default)]
    start_id: Option<i64>,
    #[serde(default)]
    web_status: Option<String>,
    #[serde(default)]
    book: Option<String>,
    #[serde(default)]
    who: Option<String>,
    /// 編纂停著的那一句（「暫停中，10/17（六）10:00 開始 · 原因」）
    #[serde(default)]
    wait: Option<String>,
    #[serde(default)]
    skipped: Option<bool>,
    /// 淺在哪：老師開補寫單時寫的缺什麼
    #[serde(default)]
    needs: Vec<String>,
}

/// 備課紀錄裡算「還留著幾個問題」用得到的（同網頁 openIssues）
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Review {
    #[serde(default)]
    left: Vec<serde_json::Value>,
    #[serde(default)]
    teaching: Vec<Teaching>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Teaching {
    #[serde(default)]
    verdict: String,
}

impl Review {
    fn open_issues(&self) -> usize {
        self.left.len() + self.teaching.iter().filter(|t| t.verdict == "沒有").count()
    }
}

impl Active {
    fn has_map(&self) -> bool {
        self.tracks.iter().any(|t| !t.levels.is_empty())
    }
}

/// 老師排好、等站長核可的草稿（核可後取代現行的）
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Draft {
    /// 核可要帶它：看的時候換了一份，後端回 409
    #[serde(default)]
    pub id: Option<i64>,
    /// 哪個角色寫的（自報）
    #[serde(default)]
    pub by: Option<String>,
    /// building、stopped、needs_redo、ready
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub progress: Option<String>,
    /// 上次請老師排時附的意見（「接著排」要帶同一句，後端才會接續而不是重來）
    #[serde(default)]
    pub note: Option<String>,
    /// 停下來的原因（stopped）
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default, deserialize_with = "loose_outline")]
    pub outline: Active,
    #[serde(default)]
    state: HashMap<String, SectionState>,
    /// 檢查沒過的（有就不能核可）
    #[serde(default)]
    pub problems: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// 草稿沒檢查過，可能缺欄位：讀不懂就當沒有，不能連現行課綱都打不開
fn loose_outline<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Active, D::Error> {
    let a: Active = serde_json::from_value(serde_json::Value::deserialize(d)?).unwrap_or_default();
    Ok(Active { preview: true, ..a })
}

impl Draft {
    /// 排完了、畫得出來
    fn shown(&self) -> bool {
        matches!(self.status.as_str(), "ready" | "needs_redo") && self.outline.has_map()
    }

    /// 可以核可的那一份；檢查沒過、舊後端沒給 id 就沒有
    pub fn approvable(&self) -> Option<i64> {
        self.id.filter(|_| self.status == "ready")
    }

    /// 地圖上面那一句：誰排的是角色自己報的，寫成「由誰排（角色自報）」，不像老師親口說
    pub fn headline(&self) -> String {
        let by = (self.by.as_deref()).filter(|b| !b.trim().is_empty());
        let who = by.map_or("新課綱由老師排".into(), |b| {
            format!(
                "新課綱由{}排（角色自報）",
                crate::items::role_name(b).trim_end()
            )
        });
        match self.status.as_str() {
            "ready" => format!("{who}，你核可後才會照它上"),
            _ => format!("{who}，檢查沒過，要重排才能核可"),
        }
    }

    /// 沒過的、提醒的，全部
    pub fn remarks(&self) -> impl Iterator<Item = &String> {
        self.problems.iter().chain(&self.warnings)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Syllabus {
    #[serde(default)]
    pub active: Option<Active>,
    #[serde(default)]
    pub draft: Option<Draft>,
    #[serde(default)]
    pub building: bool,
}

impl Syllabus {
    /// 上次存的那份只看現行的地圖：草稿可能已經換了一份，不能拿舊的去按核可；沒有現行的是 None
    fn only_current(self) -> Option<Syllabus> {
        self.current()?;
        Some(Syllabus {
            draft: None,
            building: false,
            ..self
        })
    }

    /// 看得到的草稿
    pub fn draft_shown(&self) -> Option<&Draft> {
        self.draft.as_ref().filter(|d| d.shown())
    }

    /// 現行課綱；還沒核可過就沒有
    pub fn current(&self) -> Option<&Active> {
        self.active.as_ref().filter(|a| a.has_map())
    }

    /// 地圖要畫的那一份：想看草稿、或根本還沒有現行的，就畫草稿
    pub fn outline(&self, draft: bool) -> Option<&Active> {
        let d = self.draft_shown().map(|d| &d.outline);
        match self.current() {
            Some(a) if !draft => Some(a),
            a => d.or(a),
        }
    }

    /// 排課綱那一列能按的（同網頁 SyllabusStatus）：排的途中都不能按
    pub fn draft_keys(&self) -> Vec<DraftKey> {
        let d = self.draft.as_ref();
        if self.building || d.is_some_and(|d| d.status == "building") {
            return vec![];
        }
        let any = d.is_some() || self.active.is_some();
        [
            (!any).then_some(DraftKey::First),
            d.filter(|d| d.status == "stopped")
                .map(|_| DraftKey::Resume),
            any.then_some(DraftKey::Redo),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// 「接著排」帶的意見：跟上次一樣，後端才會接續而不是重來
    pub fn resume_note(&self) -> Option<String> {
        self.draft.as_ref()?.note.clone()
    }

    /// 地圖上面那一句：有現行課綱、又在排新的；或排到一半停了。其他時候不用講（地圖或 [`Self::empty_text`] 已經講了）
    pub fn draft_text(&self) -> Option<String> {
        let d = self.draft.as_ref()?;
        match d.status.as_str() {
            "stopped" => Some(format!(
                "新課綱排到一半停了{}。排好的部分還在，可以接著排。",
                (d.error.as_deref())
                    .filter(|e| !e.trim().is_empty())
                    .map(|e| format!("（{e}）"))
                    .unwrap_or_default()
            )),
            "building" if self.current().is_some() => Some(format!(
                "老師正在排新課綱{}…（十幾分鐘到四十分鐘，可以先離開）",
                (d.progress.as_deref())
                    .map(|p| format!("：{p}"))
                    .unwrap_or_default()
            )),
            _ => None,
        }
    }

    /// 沒有地圖可畫時那一句
    pub fn empty_text(&self) -> String {
        let d = self.draft.as_ref().filter(|_| self.building);
        d.map_or("還沒有核可的課綱".into(), |d| {
            d.progress.clone().unwrap_or("老師正在排課綱".into())
        })
    }
}

/// 排課綱那一列的鈕
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftKey {
    /// 還沒排過：請老師排
    First,
    /// 排到一半停了：帶原本的意見接著排
    Resume,
    /// 附一句意見重排（先攤開一格寫意見）
    Redo,
}

impl DraftKey {
    pub fn label(self) -> &'static str {
        match self {
            DraftKey::First => "請老師排課綱",
            DraftKey::Resume => "接著排",
            DraftKey::Redo => "請老師重排…",
        }
    }
}

/// 重排意見最多幾個字（後端 SyllabusDraftIn）
pub const NOTE_MAX: usize = 300;
pub const NOTE_HINT: &str = "想怎麼改？一句話就好（可以不寫），最多 300 字";
pub const REDO_SEND: &str = "送出重排";

/// 重排意見：去掉前後空白，空的當沒寫，超過上限截掉
pub fn draft_note(s: &str) -> Option<String> {
    let s: String = s.trim().chars().take(NOTE_MAX).collect();
    (!s.is_empty()).then_some(s)
}

/// 誰停著的那一句（同網頁 stoppedWords）：`暫停中，10/17（六）10:00 開始 · 額度用完` → `老師暫停中，10/17（六）10:00 開始（額度用完）`
pub fn stopped_words(who: &str, wait: &str) -> String {
    let mut p = wait.split(" · ");
    let head = p.next().unwrap_or_default();
    let rest: Vec<_> = p.collect();
    if rest.is_empty() {
        format!("{who}{head}")
    } else {
        format!("{who}{head}（{}）", rest.join("，"))
    }
}

impl Syllabus {
    /// 「老師的說明」：為什麼要先學、每一章的介紹寫到哪；沒有要講的（舊後端、沒有先修也沒有章）→ None
    pub fn teacher_words(&self) -> Option<TeacherWords> {
        let a = self.current()?;
        let why = a.why_state.clone().unwrap_or_default();
        let guide = a.guide.as_ref().and_then(|g| g.state.clone());
        let g = guide.clone().unwrap_or_default();
        if why.total == 0 && g.total == 0 {
            return None;
        }
        let mut lines = vec![];
        if why.total > 0 {
            let asked = why.total - why.missing.min(why.total);
            let more = if why.running {
                format!("老師正在替每一對寫一句理由（問過 {asked}／{} 對），寫好會自己出現在章的說明裡。", why.total)
            } else if why.missing > 0 {
                format!("其中 {} 對老師還沒寫理由。", why.missing)
            } else {
                format!("老師寫了理由的有 {} 對（其餘的課綱裡看不出具體理由，沒有硬寫）；點一章就看得到。", why.written)
            };
            lines.push(format!(
                "這份課綱有 {} 對「要先學 A 才學 B」。{more}",
                why.total
            ));
        }
        if g.total > 0 {
            let mut l = format!("每一章的簡短介紹：{} 章裡寫好 {} 章", g.total, g.written);
            if g.missing > 0 {
                l += &format!("、還沒寫 {} 章", g.missing);
            }
            if g.dropped > 0 {
                l += &format!(
                    "、{} 章寫出來的沒通過檢查（不顯示，那一章照課綱寫的講）",
                    g.dropped
                );
            }
            l += "。";
            l += if g.running {
                "老師正在寫，寫好會自己出現。"
            } else if g.advice_stale {
                "現在的建議還沒照最新的進度寫。"
            } else {
                ""
            };
            lines.push(l);
        }
        let running = why.running || g.running;
        let todo = why.missing > 0 || (guide.is_some() && (g.missing > 0 || g.advice_stale));
        if let Some(w) = why.stopped.as_deref().filter(|_| running || todo) {
            let tail = if running {
                "寫到一半的會停在這裡，到時候自己接著寫。"
            } else {
                "現在按會先排著，到時候自己開始寫。"
            };
            lines.push(format!("{}。{tail}", stopped_words("老師", w)));
        }
        let ask = (!running && todo).then_some(if why.missing > 0 {
            Write::Why
        } else {
            Write::Guide
        });
        Some(TeacherWords { lines, ask })
    }
}

/// 按了「請老師寫」之後那一句；queued＝有排進去（沒排：已經在寫、沒有要寫的、老師暫停中）
pub fn written_text(queued: bool) -> &'static str {
    if queued {
        "送出了，老師開始寫（約十分鐘），寫好會自己出現在章的說明裡。"
    } else {
        "這次沒有排：老師已經在寫，或現在沒有要寫的。"
    }
}

/// 送出排課綱之後那一句；resumed＝接著上次排好的部分
pub fn drafted_text(resumed: bool) -> &'static str {
    if resumed {
        "送出了，老師接著排（排好的部分還在）；十幾分鐘到四十分鐘，可以先離開。"
    } else {
        "送出了，老師開始排課綱；十幾分鐘到四十分鐘，排好會出現在這裡等你核可。"
    }
}

/// 按了核可之後：要說的、有沒有核可成、重拿的課綱（拿不到是 None）
pub struct Approved {
    pub said: String,
    pub ok: bool,
    pub syllabus: Option<Syllabus>,
}

/// 「全部核可」名單上的一科
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    pub tutor: String,
    pub name: String,
    /// 列名單那時的草稿；沒有就不能核可（原因在 note）
    pub id: Option<i64>,
    /// 會換掉現行的、或為什麼不能核可
    pub note: Option<String>,
}

impl Pending {
    fn new(tutor: &str, name: &str, got: Result<Syllabus>) -> Self {
        let (id, note) = match got {
            Ok(s) => match s.draft_shown() {
                Some(d) if d.approvable().is_some() => (
                    d.approvable(),
                    s.current().map(|_| "會換掉現行的課綱".into()),
                ),
                Some(_) => (None, Some("檢查沒過，要重排才能核可".into())),
                None => (None, Some("現在沒有等你核可的草稿".into())),
            },
            Err(e) => (None, Some(format!("讀不到課綱：{e}"))),
        };
        Pending {
            tutor: tutor.into(),
            name: name.into(),
            id,
            note,
        }
    }
}

/// 「全部核可」名單底下、真的送出前說清楚會怎樣
pub const APPROVE_ALL_ASK: &str =
    "還沒送出，按「確定核可」才算。核可後就照這幾份上課，老師會開始備第一堂。";

/// 「全部核可」送完，一科的結果
#[derive(Debug, Clone, PartialEq)]
pub struct Sent {
    pub tutor: String,
    pub name: String,
    pub ok: bool,
    pub said: String,
}

/// 送完要列的每一行、是不是好消息：沒成功的在前（原因一樣的併一行），成功的合成一行
pub fn sent_lines(l: &[Sent]) -> Vec<(String, bool)> {
    let ok: Vec<&str> = (l.iter().filter(|s| s.ok))
        .map(|s| s.name.as_str())
        .collect();
    let done = (!ok.is_empty()).then(|| {
        let all = format!("核可了 {} 科：{}", ok.len(), ok.join("、"));
        (all, true)
    });
    let mut bad: Vec<(&str, Vec<&str>)> = vec![];
    for s in l.iter().filter(|s| !s.ok) {
        match bad.iter_mut().find(|(w, _)| *w == s.said) {
            Some((_, l)) => l.push(&s.name),
            None => bad.push((&s.said, vec![&s.name])),
        }
    }
    let line = |(w, l): (&str, Vec<&str>)| {
        let (n, l) = (l.len(), l.join("、"));
        let w = w
            .strip_prefix("沒有核可：")
            .unwrap_or(w)
            .trim_end_matches('。');
        (format!("{n} 科沒核可（{l}）：{w}。要再按一次"), false)
    };
    bad.into_iter().map(line).chain(done).collect()
}

impl Client {
    /// 有草稿在等的每一科（照名冊的順序）和現在那一份的 id。一科讀不到只寫在那一科，不擋別科
    pub fn pending_drafts(&self) -> Result<Vec<Pending>> {
        let r = self.tutor_roster()?;
        let ids = r.ordered().into_iter().filter(|t| r.tutors[*t].draft);
        let got: Vec<_> = std::thread::scope(|s| {
            let l: Vec<_> = ids
                .map(|t| (t, s.spawn(|| self.tutor_syllabus(t))))
                .collect();
            (l.into_iter())
                .map(|(t, h)| (t, h.join().expect("拿課綱的執行緒")))
                .collect()
        });
        if (got.iter()).any(|(_, g)| matches!(g, Err(ApiError::Unauthorized))) {
            return Err(ApiError::Unauthorized);
        }
        Ok((got.into_iter())
            .map(|(t, g)| Pending::new(t, &r.tutors[t].topic, g))
            .collect())
    }

    /// 一科一科核可名單上的那一份；一科沒成功不擋後面的，只有金鑰失效才停
    pub fn approve_all(&self, l: &[Pending]) -> Result<Vec<Sent>> {
        (l.iter())
            .filter_map(|p| Some((p, p.id?)))
            .map(|(p, id)| {
                let a = self.approve_syllabus(&p.tutor, id)?;
                Ok(Sent {
                    tutor: p.tutor.clone(),
                    name: p.name.clone(),
                    ok: a.ok,
                    said: a.said,
                })
            })
            .collect()
    }

    /// 老師名冊和學院
    pub fn tutor_roster(&self) -> Result<Roster> {
        self.get_kept("/knowledge/agents/tutor/roster", &[])
    }

    /// 每位有新課綱的老師的課（tutor id → 課）
    pub fn tutor_courses(&self) -> Result<HashMap<String, Course>> {
        self.get_kept("/knowledge/agents/tutor/courses", &[])
    }

    /// 進行中的線，上次上課新的在前，最多 8 列（後端排好、截好）
    pub fn tutor_courses_mine(&self) -> Result<Vec<MineRow>> {
        self.get_kept("/knowledge/agents/tutor/courses/mine", &[])
    }

    /// 一位老師的課綱；不排課綱的老師（404）是空的。tutor 只能是名冊裡的 id，網址裡不會有別的字
    pub fn tutor_syllabus(&self, tutor: &str) -> Result<Syllabus> {
        let path = format!("/knowledge/agents/tutor/{}/syllabus", url_seg(tutor));
        let mut s: Syllabus = match self.get_kept(&path, &[]) {
            Err(ApiError::Http(404)) => return Ok(Syllabus::default()),
            got => got?,
        };
        if self.only_kept() {
            s = (s.only_current()).ok_or(ApiError::Network("沒有上次的內容".into()))?;
        }
        if let Some(d) = &mut s.draft {
            d.outline.state = std::mem::take(&mut d.state);
        }
        Ok(s)
    }

    /// 站長核可草稿 → 現行，後端接著排第一堂的備課。id 是他看的那一份；不管成不成都重拿，換了一份就看得到新的
    pub fn approve_syllabus(&self, tutor: &str, id: i64) -> Result<Approved> {
        let path = format!(
            "/knowledge/agents/tutor/{}/syllabus/approve",
            url_seg(tutor)
        );
        let sent = (self.post(&path, &serde_json::json!({"draft_id": id}))).and_then(check_detail);
        if matches!(sent, Err(ApiError::Unauthorized)) {
            return Err(ApiError::Unauthorized);
        }
        let syllabus = self.tutor_syllabus(tutor).ok();
        let swapped = (syllabus.as_ref())
            .and_then(|s| s.draft_shown()?.id)
            .is_some_and(|now| now != id);
        let (said, ok) = match sent {
            Ok(mut r) => match r.body_mut().read_json::<serde_json::Value>() {
                Ok(v) => (approved_text(v["queued"] == true).into(), true),
                // 後端不在時，前面的網頁伺服器會回一張網頁：不算核可了
                Err(_) => ("沒有核可：伺服器沒有回結果，等一下再試".into(), false),
            },
            Err(e) => (approve_failure(&e, swapped), false),
        };
        Ok(Approved { said, ok, syllabus })
    }

    /// 請老師排（重排、接著排）一份課綱草稿；回後端有沒有接著上次的。已經在排、老師暫停中、AI 額度用完 → 409 照原話
    pub fn draft_syllabus(&self, tutor: &str, note: Option<&str>) -> Result<bool> {
        let path = format!("/knowledge/agents/tutor/{}/syllabus/draft", url_seg(tutor));
        let body = note.map_or(serde_json::json!({}), |n| serde_json::json!({ "note": n }));
        let mut r = self.post(&path, &body).and_then(check_detail)?;
        let v = r.body_mut().read_json::<serde_json::Value>();
        Ok(v.is_ok_and(|v| v["resumed"] == true))
    }

    /// 請老師寫「為什麼要先學」或每一章的介紹；回有沒有排進去。沒有現行課綱 → 404
    pub fn ask_teacher_write(&self, tutor: &str, what: Write) -> Result<bool> {
        let path = format!(
            "/knowledge/agents/tutor/{}/syllabus/{}",
            url_seg(tutor),
            what.name()
        );
        let mut r = self
            .post(&path, &serde_json::json!({}))
            .and_then(check_detail)?;
        let v = r.body_mut().read_json::<serde_json::Value>();
        Ok(v.is_ok_and(|v| v["queued"] == true))
    }

    /// 太淺的那一節：現在就請編纂回原書重讀（不等每週名額）
    pub fn refill_section(&self, tutor: &str, key: &str) -> Result<()> {
        let path = format!(
            "/knowledge/agents/tutor/{}/syllabus/refill/{}",
            url_seg(tutor),
            url_seg(key)
        );
        self.post(&path, &serde_json::json!({}))
            .and_then(check_detail)
            .map(drop)
    }

    /// 請老師重備這一堂：還沒上完的那一堂作廢、這一節排成下一堂重備
    pub fn rebuild_section(&self, tutor: &str, key: &str) -> Result<()> {
        let path = format!(
            "/knowledge/agents/tutor/{}/syllabus/rebuild",
            url_seg(tutor)
        );
        self.post(&path, &serde_json::json!({ "section_key": key }))
            .and_then(check_detail)
            .map(drop)
    }
}

/// 網址的一段：只留英數、- 和 _（老師 id 都是這樣），其他字拿掉
pub(crate) fn url_seg(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect()
}

/// 一節在地圖色帶上的一段：過關，或五種教材狀態之一（同網頁 FILL_LABEL）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seg {
    Passed,
    Ready,
    Thin,
    Unlinked,
    Book,
    None,
}

impl Seg {
    /// 圖例的順序
    pub const ALL: [Seg; 6] = [
        Seg::Passed,
        Seg::Ready,
        Seg::Thin,
        Seg::Unlinked,
        Seg::Book,
        Seg::None,
    ];

    /// 每種各幾節（圖例後面的數字）
    pub fn counts(all: impl IntoIterator<Item = Seg>) -> [usize; 6] {
        let mut n = [0; 6];
        for s in all {
            n[Seg::ALL.iter().position(|k| *k == s).unwrap_or(5)] += 1;
        }
        n
    }

    pub fn label(self) -> &'static str {
        match self {
            Seg::Passed => "過關",
            Seg::Ready => "可以上課",
            Seg::Thin => "進了 wiki，內容太淺",
            Seg::Unlinked => "進了 wiki，沒對到這一節",
            Seg::Book => "有書，沒進 wiki",
            Seg::None => "沒書",
        }
    }
}

/// 一章現在怎樣：每一節都過關｜有可以上的節｜教材都還沒到
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChapterState {
    Done,
    Open,
    Waiting,
}

impl ChapterState {
    pub fn label(self) -> &'static str {
        match self {
            ChapterState::Done => "這一章過關了",
            ChapterState::Open => "有可以上的節",
            ChapterState::Waiting => "教材還沒到",
        }
    }
}

impl Active {
    /// 一節的狀態：過關優先；後端給了教材狀態就照它，沒給（舊資料）有頁就是可以上課、沒頁照那一章的書在哪
    pub fn seg(&self, s: &Section, chapter: &Chapter) -> Seg {
        if self.state.get(&s.key).is_some_and(|x| x.passed) {
            return Seg::Passed;
        }
        let fill = self.fill.get(&s.key).map(String::as_str);
        let book = || self.books.iter().find(|b| b.title == chapter.book);
        match fill {
            Some("ready") => Seg::Ready,
            Some("thin") => Seg::Thin,
            Some("unlinked") => Seg::Unlinked,
            Some("book") => Seg::Book,
            Some(_) => Seg::None,
            None if !s.pages.is_empty() => Seg::Ready,
            None => match book().map(|b| b.status.as_str()) {
                Some("wiki") => Seg::Unlinked,
                Some("library") => Seg::Book,
                _ => Seg::None,
            },
        }
    }

    pub fn segs(&self, c: &Chapter) -> Vec<Seg> {
        c.sections.iter().map(|s| self.seg(s, c)).collect()
    }

    /// 還沒有教材的節（沒書、有書沒進 wiki、進了 wiki 沒對到）：缺口帳的書列在這些節底下
    pub fn lacking(&self) -> Vec<&str> {
        let chapters = self
            .tracks
            .iter()
            .flat_map(|t| &t.levels)
            .flat_map(|l| &l.chapters);
        chapters
            .flat_map(|c| c.sections.iter().map(move |s| (s, c)))
            .filter(|(s, c)| matches!(self.seg(s, c), Seg::None | Seg::Book | Seg::Unlinked))
            .map(|(s, _)| s.key.as_str())
            .collect()
    }
}

pub fn chapter_state(segs: &[Seg]) -> ChapterState {
    if !segs.is_empty() && segs.iter().all(|s| *s == Seg::Passed) {
        ChapterState::Done
    } else if segs.iter().any(|s| matches!(s, Seg::Ready | Seg::Thin)) {
        ChapterState::Open
    } else {
        ChapterState::Waiting
    }
}

/// 地圖的尺寸（單位同網頁 viewBox；畫的時候整張照寬度縮放）
pub const LABEL_W: f32 = 124.;
/// 兩行 12 級字＋往內縮的色帶
pub const NODE_H: f32 = 52.;
pub const GAP_X: f32 = 20.;
pub const GAP_Y: f32 = 10.;
pub const PAD_Y: f32 = 12.;
pub const LEVEL_H: f32 = 20.;
pub const TOP: f32 = 8.;

/// 一欄多寬：程度少的課綱格子放寬，章名才寫得完；程度多的用窄的，整張才不會太寬
pub fn col_width(cols: usize) -> f32 {
    match cols {
        0..=3 => 320.,
        4 => 250.,
        _ => 176.,
    }
}

/// 地圖上的一章
#[derive(Debug, Clone)]
pub struct Node {
    /// 第幾條線、第幾個程度、第幾章（都從 0 起），用來回頭拿課綱裡的那一章
    pub track: usize,
    pub level: usize,
    pub chapter: usize,
    /// 在那個程度裡的章號（1 起，跟課綱那棵樹同一套）
    pub no: usize,
    pub x: f32,
    pub y: f32,
}

/// from 是要先學的那一章，to 是學完它才接得上的；cross＝跨主題線
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub cross: bool,
}

/// 一條線那一排：左邊寫線名，每個程度的欄名
#[derive(Debug, Clone)]
pub struct Row {
    pub track: usize,
    pub y: f32,
    pub h: f32,
    pub levels: Vec<(f32, f32)>,
}

#[derive(Debug, Clone, Default)]
pub struct Map {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub rows: Vec<Row>,
    pub w: f32,
    pub h: f32,
    pub node_w: f32,
}

/// 欄最窄多寬：再窄章名一行放不到十個字，寧可橫向捲
pub const MIN_COL: f32 = 150.;

/// 課綱 → 地圖（同網頁 graphOf）。每條線一排、每個程度一欄，同一個程度的章由上往下疊。
/// width 是能用的寬：放不下照網頁的欄寬時欄縮窄（最窄 [`MIN_COL`]），網頁是整張 SVG 縮小、字跟著變小。
/// 線：章寫的先修（同一條線裡緊接在前面那一章不畫，位置已經說了）＋主題線寫的先修（那個程度的最後一章 → 這條線的第一章）。
/// 指到課綱裡沒有的章、別位老師的課不畫。
pub fn map_of(tracks: &[SyllabusTrack], width: f32) -> Map {
    let cols = tracks
        .iter()
        .map(|t| t.levels.len())
        .max()
        .unwrap_or(0)
        .max(1);
    let fit = (width - LABEL_W - 8.) / cols as f32;
    let col_w = col_width(cols).min(fit.max(MIN_COL));
    let mut m = Map {
        node_w: col_w - GAP_X,
        w: LABEL_W + cols as f32 * col_w + 8.,
        ..Map::default()
    };
    // (線名, 章名) → 節點；每條線照順序的節點
    let mut by: HashMap<(&str, &str), usize> = HashMap::new();
    let mut seq: Vec<Vec<usize>> = Vec::new();
    let mut y = TOP;
    for (ti, t) in tracks.iter().enumerate() {
        let tall = t
            .levels
            .iter()
            .map(|l| l.chapters.len())
            .max()
            .unwrap_or(0)
            .max(1) as f32;
        let h = PAD_Y * 2. + LEVEL_H + tall * NODE_H + (tall - 1.) * GAP_Y;
        let levels: Vec<(f32, f32)> = (0..t.levels.len())
            .map(|col| (LABEL_W + col as f32 * col_w + GAP_X / 2., y + PAD_Y + 11.))
            .collect();
        let mut mine = Vec::new();
        for (li, lv) in t.levels.iter().enumerate() {
            for (ci, c) in lv.chapters.iter().enumerate() {
                let id = m.nodes.len();
                by.entry((&t.title, &c.title)).or_insert(id);
                mine.push(id);
                m.nodes.push(Node {
                    track: ti,
                    level: li,
                    chapter: ci,
                    no: ci + 1,
                    x: levels[li].0,
                    y: y + PAD_Y + LEVEL_H + ci as f32 * (NODE_H + GAP_Y),
                });
            }
        }
        m.rows.push(Row {
            track: ti,
            y,
            h,
            levels,
        });
        seq.push(mine);
        y += h;
    }
    m.h = y + 8.;

    let mut seen = HashSet::new();
    let mut add = |m: &mut Map, from: usize, to: usize, cross: bool| {
        if from != to && seen.insert((from, to)) {
            m.edges.push(Edge { from, to, cross });
        }
    };
    for (ti, t) in tracks.iter().enumerate() {
        let mine = &seq[ti];
        for r in t.requires.iter().filter(|r| r.tutor.is_none()) {
            let last = (tracks.iter().find(|x| x.title == r.track))
                .and_then(|x| x.levels.iter().find(|l| l.name == r.level))
                .and_then(|l| l.chapters.last());
            if let (Some(last), Some(&first)) = (last, mine.first()) {
                if let Some(&from) = by.get(&(r.track.as_str(), last.title.as_str())) {
                    add(&mut m, from, first, r.track != t.title);
                }
            }
        }
        for lv in &t.levels {
            for c in &lv.chapters {
                let Some(&to) = by.get(&(t.title.as_str(), c.title.as_str())) else {
                    continue;
                };
                let at = mine.iter().position(|&n| n == to);
                for r in &c.requires {
                    let track = r.track.as_deref().unwrap_or(&t.title);
                    let Some(&from) = by.get(&(track, r.chapter.as_str())) else {
                        continue;
                    };
                    let prev = at.and_then(|i| i.checked_sub(1)).map(|i| mine[i]);
                    if track == t.title && prev == Some(from) {
                        continue;
                    }
                    add(&mut m, from, to, track != t.title);
                }
            }
        }
    }
    m
}

impl Map {
    /// 一條線的貝茲曲線（起點、兩個控制點、終點）：往右的右緣出左緣進；同一欄兩端都走右緣；往左的左緣出右緣進
    pub fn edge_curve(&self, e: &Edge) -> [(f32, f32); 4] {
        let (a, b, w) = (&self.nodes[e.from], &self.nodes[e.to], self.node_w);
        let (ay, by) = (a.y + NODE_H / 2., b.y + NODE_H / 2.);
        if b.level > a.level {
            let (x1, x2) = (a.x + w, b.x);
            [(x1, ay), (x1 + 28., ay), (x2 - 28., by), (x2, by)]
        } else if b.level == a.level {
            let x = a.x + w;
            [(x, ay), (x + 22., ay), (x + 22., by), (x, by)]
        } else {
            let (x1, x2) = (a.x, b.x + w);
            [(x1, ay), (x1 - 28., ay), (x2 + 28., by), (x2, by)]
        }
    }
}

impl Map {
    /// 連到這一章的線：平常畫的那些，加上同一條線緊接的前後章（平常不畫，位置已經說了；點開時補出來）
    pub fn links(&self, id: usize) -> Vec<Edge> {
        let mut out: Vec<Edge> = [(id.checked_sub(1), Some(id)), (Some(id), Some(id + 1))]
            .into_iter()
            .filter_map(|(a, b)| {
                let (from, to) = (a?, b?);
                let same = self.nodes.get(from)?.track == self.nodes.get(to)?.track;
                same.then_some(Edge {
                    from,
                    to,
                    cross: false,
                })
            })
            .collect();
        for e in self.edges.iter().filter(|e| e.from == id || e.to == id) {
            if !out.contains(e) {
                out.push(*e);
            }
        }
        out
    }

    /// 在第 row 排底下空出 h 放攤開的說明，後面的排往下推；回傳空出來那塊的 y
    pub fn open_gap(&mut self, row: usize, h: f32) -> f32 {
        let at = self.rows[row].y + self.rows[row].h;
        for n in self.nodes.iter_mut().filter(|n| n.track > row) {
            n.y += h;
        }
        for r in self.rows.iter_mut().skip(row + 1) {
            r.y += h;
            for l in &mut r.levels {
                l.1 += h;
            }
        }
        self.h += h;
        at
    }
}

/// 點開的那一章旁邊的一章：哪一格、`主題線 · 章名`、現在怎樣、為什麼有先後
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Near {
    pub node: usize,
    pub name: String,
    pub state: ChapterState,
    pub why: Option<String>,
}

/// 攤開的一章裡的一節；blocked＝先修的節還沒過關
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionRow {
    pub key: String,
    pub text: String,
    pub seg: Seg,
    pub blocked: bool,
    /// 下一堂就是它
    pub next: bool,
    /// 可以選來上：有教材，而且不是已經排好的下一堂（同網頁 SyllabusPick）
    pub pick: bool,
    /// blocked 時第一個還沒過關的先修：地圖第幾格、那一節的 key、`章名 · 1.2 節名`（點了跳過去）
    pub wait: Option<(usize, String, String)>,
    /// 內容太淺：卡在哪、淺在哪、能按的
    pub thin: Option<ThinRow>,
    /// 備好還沒上完、按了有用時才有的「請老師重備這一堂」
    pub rebuild: Option<Rebuild>,
}

/// 點開一章時地圖只亮它和前後的章：說一聲，淡掉的不是沒有教材
pub const FOCUS_HINT: &str =
    "地圖上只亮這一章和前後的章，其他的調淡了（不是沒有教材）；收起來就看全部";

/// 選一節來上的兩種：按鈕的字、按了會怎樣
pub const PICKS: [(bool, &str, &str); 2] = [
    (false, "上這一節", "只上這一次，上完回到原本的進度。"),
    (
        true,
        "從這裡開始往下",
        "這條線的進度移到這一節，前面沒上的不會標成過關。",
    ),
];

/// 選好之後那一句；waiting＝老師停著（原因寫在老師名字底下）
pub fn picked_text(from_here: bool, waiting: bool) -> String {
    let what = if from_here {
        "這條線的進度移到這一節了"
    } else {
        "下一堂會上這一節"
    };
    format!("{what}；{}。", prep_tail(waiting))
}

fn prep_tail(waiting: bool) -> &'static str {
    if waiting {
        "老師停著，開工後自己會備課，你不用做什麼"
    } else {
        "老師備課約十幾分鐘，備好就能上"
    }
}

/// 教室裡其他會寫進帳號的鈕（排課綱、缺口、重讀、重備）沒送成那一句；401 由呼叫的地方回登入
pub fn sent_failure(e: &ApiError) -> String {
    match e {
        ApiError::Http(403) | ApiError::Refused(403, _) => {
            "沒有送出：這個連結還不能做這件事，請到設定按重新連結".into()
        }
        ApiError::Http(429) | ApiError::Refused(429, _) => {
            "沒有送出：按太快了，等一分鐘再按".into()
        }
        e => format!("沒有送出：{e}"),
    }
}

/// 「請老師重備這一堂」（同網頁 SyllabusPick 的 Rebuild）：Held＝編纂正在補這一節的教材，現在重備還是用舊的，先收起來
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rebuild {
    Held,
    /// started＝這一堂已經開始上了，按了先問一次；outdated＝教材在備好之後更新了
    Go {
        started: bool,
        outdated: bool,
    },
}

pub const REBUILD_LABEL: &str = "請老師重備這一堂";
pub const REBUILD_ASK: &str = "這一堂你已經開始上了，重備之後會從第一張重新來（作答紀錄留著）。";
pub const REBUILD_HELD: &str = "編纂正在補這一節的教材，現在重備還是用舊的，先不用按。補好之後：這一堂你還沒開始上，老師會自己照新教材重備；上過的話，這裡會出現「教材更新了」再按";

impl Rebuild {
    /// 鈕旁邊那一句：按了會怎樣
    pub fn help(self) -> &'static str {
        match self {
            Rebuild::Held => REBUILD_HELD,
            Rebuild::Go { outdated: true, .. } => {
                "教材在備好之後更新了：這一堂作廢、老師照新的教材重備（十幾分鐘），備好就是下一堂"
            }
            Rebuild::Go { .. } => {
                "讓老師重寫一次（十幾分鐘），可能修掉備課紀錄裡還留著的問題；教材沒變，內容不會變深"
            }
        }
    }
}

/// 重備送出之後那一句
pub fn rebuilt_text(waiting: bool) -> String {
    format!(
        "這一堂作廢了，老師會重備這一節，下一堂就上新的；{}。",
        prep_tail(waiting)
    )
}

/// 太淺的節那一塊（同網頁 ThinNeeds、thinWords）：卡在哪一步、淺在哪、能按的
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThinRow {
    pub line: String,
    pub needs: Vec<String>,
    /// 等你按「開始」的那一件：id、鈕的字、按了之後那一句
    pub start: Option<(i64, &'static str, String)>,
    /// 「現在就請編纂重讀」：鈕的字、按了之後那一句
    pub refill: Option<(String, String)>,
}

impl Thin {
    fn row(&self) -> Option<ThinRow> {
        let who = self
            .who
            .as_deref()
            .filter(|w| !w.is_empty())
            .unwrap_or("編纂");
        let book = (self.book.as_deref())
            .filter(|b| !b.is_empty())
            .map_or("那本書".to_owned(), |b| format!("《{b}》"));
        let hold = (self.wait.as_deref())
            .map_or(String::new(), |w| format!("，但{}", stopped_words(who, w)));
        let web = self.state == "web";
        let ask = self.web_status.as_deref() == Some("proposed");
        let line = match self.state.as_str() {
            "queued" => format!("已排給{who}回{book}重讀{hold}；補好之後這一節會標「教材更新了」，你不用做什麼"),
            "proposed" => format!("要回{book}重讀的章挑好了，等你按「開始重讀」才會排給{who}{hold}"),
            "go" => format!("明天早上老師看缺口時會排給{who}回{book}重讀，你不用做什麼"),
            "capped" => format!("{who}這週的重讀名額（每週 2 章）用完了，下週再排{book}，你不用做什麼"),
            "cancelled" => format!("你取消了回{book}重讀，系統不會再自己排；要補的話按「現在就請{who}重讀」"),
            "busy" => format!("{book}還有一件整理沒做完{hold}，整理完才排重讀，你不用做什麼"),
            "no_book" if self.skipped == Some(true) => format!("你選了先不用{book}，這一節照現在的教材上課"),
            "no_book" => format!("要重讀的{book}還不在書庫，書到了才排重讀（書在老師想加的書裡處理）"),
            "resource" => format!("{book}沒辦法回頭重讀（沒有原書檔，或書摘頁沒有章節表），這一節要靠另一本書補"),
            "nochapter" => format!("{who}看過{book}的目錄，沒有一章寫到這件事，這一節要靠另一本書補"),
            "web" if ask => format!("{book}裡沒寫到這件事（{who}看過目錄）；按「去 game8 查」，請{who}上 game8 找到再補進 wiki{hold}"),
            "web" => format!("已請{who}上 game8 查{hold}；查到會補進 wiki、這一節標「教材更新了」，你不用做什麼"),
            "webmiss" => format!("{book}跟 game8 都沒寫到這件事，這一節照現在的教材上課"),
            // 不認得的（新後端多一種）：有淺在哪就照樣列
            _ if self.needs.is_empty() => return None,
            _ => String::new(),
        };
        let paused = if self.wait.is_some() {
            "；不過它現在暫停中，要等它恢復"
        } else {
            ""
        };
        let start = (self.start_id)
            .filter(|_| self.state == "proposed" || (web && ask))
            .map(|id| {
                let (label, what) = if web {
                    ("去 game8 查", "上 game8 查")
                } else {
                    ("開始重讀", "重讀")
                };
                (
                    id,
                    label,
                    format!("排給{who}了，下一輪（10 分鐘內）就會開始{what}{paused}。"),
                )
            });
        let refill = matches!(self.state.as_str(), "capped" | "go" | "cancelled").then(|| {
            (
                format!("現在就請{who}重讀（不等每週名額）"),
                format!("送出了 · 第 1 步：老師正在挑要重讀哪幾章（一兩分鐘），挑好就排給{who}，你不用再按。"),
            )
        });
        Some(ThinRow {
            line,
            needs: self.needs.clone(),
            start,
            refill,
        })
    }
}

/// 沒選成那一句（401 由呼叫的地方回登入）。看得到教室卻不能選，多半是舊金鑰少了寫入
pub fn pick_failure(e: &ApiError) -> String {
    match e {
        ApiError::Http(403) | ApiError::Refused(403, _) => {
            "沒有選成：這個連結還不能選課，請到設定按重新連結".into()
        }
        e => format!("沒有選成：{e}"),
    }
}

/// 按核可後、真的送出前說清楚會怎樣
pub fn approve_warning(replaces: bool) -> &'static str {
    if replaces {
        "核可後就照這一份上課，現行的課綱會被換掉。"
    } else {
        "核可後就照這一份上課。"
    }
}

/// 核可之後那一句；queued＝第一堂的備課排進去了
fn approved_text(queued: bool) -> &'static str {
    if queued {
        "核可了；老師備第一堂約十幾分鐘，備好就能上。"
    } else {
        "核可了；第一堂還沒開始備，選一節就會排。"
    }
}

/// 沒核可成那一句；swapped＝看的時候草稿換了一份（畫面已經是新的）
fn approve_failure(e: &ApiError, swapped: bool) -> String {
    match e {
        _ if swapped => "草稿剛換了一份，現在看到的是新的，看過再核可。".into(),
        ApiError::Http(403) | ApiError::Refused(403, _) => {
            "沒有核可：這個連結還不能核可課綱，請到設定按重新連結".into()
        }
        e => format!("沒有核可：{e}"),
    }
}

impl SectionRow {
    /// 點得開：能選來上，或底下有太淺、重備的東西
    pub fn opens(&self) -> bool {
        self.pick || self.thin.is_some() || self.rebuild.is_some()
    }

    pub fn label(&self) -> &'static str {
        if self.blocked {
            "先修還沒過關"
        } else {
            self.seg.label()
        }
    }
}

/// 點開一章看到的（同網頁 ChapterCard）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detail {
    pub title: String,
    /// `主題線 · 程度 · 第 2 章`
    pub place: String,
    pub intro: Option<String>,
    pub before: Vec<Near>,
    pub after: Vec<Near>,
    pub sections: Vec<SectionRow>,
}

impl Active {
    fn chapter(&self, n: &Node) -> &Chapter {
        &self.tracks[n.track].levels[n.level].chapters[n.chapter]
    }

    /// 地圖第 id 格攤開的內容；m 要是同一份課綱排出來的
    pub fn detail(&self, m: &Map, id: usize) -> Option<Detail> {
        let me = m.nodes.get(id)?;
        let ch = self.chapter(me);
        let track = &self.tracks[me.track];
        let key = |n: &Node| format!("{}|{}", self.tracks[n.track].title, self.chapter(n).title);
        // 老師寫的那一句優先；沒寫就拿課綱第一條「哪一節用到哪一節」
        let why = |from: &Node, to: &Node| {
            let told = (self.why.as_ref())
                .and_then(|w| w.get(&format!("{}>{}", key(from), key(to))))
                .filter(|w| !w.trim().is_empty());
            told.cloned().or_else(|| {
                let (a, b) = (self.chapter(from), self.chapter(to));
                b.sections.iter().find_map(|s| {
                    let need = a.sections.iter().find(|x| s.needs.contains(&x.key))?;
                    Some(format!("「{}」會用到「{}」", s.title, need.title))
                })
            })
        };
        let near = |n: usize, before: bool| {
            let x = &m.nodes[n];
            let c = self.chapter(x);
            Near {
                node: n,
                name: format!("{} · {}", self.tracks[x.track].title, c.title),
                state: chapter_state(&self.segs(c)),
                why: if before { why(x, me) } else { why(me, x) },
            }
        };
        let links = m.links(id);
        let passed = |k: &String| self.state.get(k).is_some_and(|x| x.passed);
        // 先修的那一節在地圖哪一格
        let find = |k: &String| {
            m.nodes.iter().enumerate().find_map(|(at, n)| {
                let c = self.chapter(n);
                let i = c.sections.iter().position(|x| x.key == *k)?;
                let name = format!("{} · {}.{} {}", c.title, n.no, i + 1, c.sections[i].title);
                Some((at, k.clone(), name))
            })
        };
        let sections = (ch.sections.iter().enumerate())
            .map(|(i, s)| {
                let seg = self.seg(s, ch);
                let next = self.target.as_deref() == Some(&s.key);
                let blocked = matches!(seg, Seg::Ready | Seg::Thin) && !s.needs.iter().all(passed);
                let thin = (self.thin.get(&s.key)).filter(|_| !self.preview && seg == Seg::Thin);
                let outdated = self.outdated.contains(&s.key);
                let issues = (self.review.get(&s.key)).is_some_and(|r| r.open_issues() > 0);
                let refilling = (self.thin.get(&s.key))
                    .is_some_and(|t| matches!(t.state.as_str(), "queued" | "busy"));
                let ready = self.prepared.get(&s.key).is_some_and(|p| p == "ready");
                let rebuild =
                    (!self.preview && ready && !s.pages.is_empty() && (outdated || issues)).then(
                        || match refilling && !outdated {
                            true => Rebuild::Held,
                            false => Rebuild::Go {
                                started: self.started.contains(&s.key),
                                outdated,
                            },
                        },
                    );
                SectionRow {
                    key: s.key.clone(),
                    text: format!("{}.{} {}", me.no, i + 1, s.title),
                    seg,
                    // 沒教材的先說沒教材（同網頁 sectionStatus）
                    blocked,
                    next,
                    pick: !self.preview && !next && !s.pages.is_empty(),
                    wait: (s.needs.iter().filter(|k| !passed(k)))
                        .find_map(find)
                        .filter(|_| blocked),
                    thin: thin.and_then(Thin::row),
                    rebuild,
                }
            })
            .collect();
        Some(Detail {
            title: ch.title.clone(),
            place: format!(
                "{} · {} · 第 {} 章",
                track.title, track.levels[me.level].name, me.no
            ),
            intro: (self.guide.as_ref())
                .and_then(|g| g.intro.get(&key(me)))
                .filter(|s| !s.trim().is_empty())
                .cloned(),
            before: (links.iter().filter(|e| e.to == id))
                .map(|e| near(e.from, true))
                .collect(),
            after: (links.iter().filter(|e| e.from == id))
                .map(|e| near(e.to, false))
                .collect(),
            sections,
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn 圖例_每種幾節() {
        use super::Seg::*;
        assert_eq!(
            super::Seg::counts([Passed, Ready, Ready, None, Book, Book, Book]),
            [1, 2, 0, 0, 3, 1]
        );
    }

    use super::*;

    fn outline() -> Vec<SyllabusTrack> {
        serde_json::from_value(serde_json::json!([
          {"title": "母音", "requires": [], "levels": [
            {"name": "入門", "chapters": [
              {"title": "單母音", "book": "韓文", "requires": [], "sections": [
                {"key": "a1", "title": "ㅏ", "pages": ["p"]}, {"key": "a2", "title": "ㅓ", "pages": []}]},
              {"title": "雙母音", "book": "韓文", "requires": [{"chapter": "單母音"}], "sections": []}]},
            {"name": "進階", "chapters": [
              {"title": "連音", "book": "", "requires": [{"chapter": "單母音"}], "sections": []}]}]},
          {"title": "子音", "requires": [{"track": "母音", "level": "入門"}, {"tutor": "lingo", "track": "x", "level": "y"}],
           "levels": [{"name": "入門", "chapters": [
              {"title": "平音", "book": "", "requires": [{"track": "母音", "chapter": "連音"}, {"chapter": "沒有這章"}], "sections": []}]}]}
        ]))
        .unwrap()
    }

    // mutation：403 又說成沒有教室權限、或別的錯也叫人重新連結 → 紅
    #[test]
    fn pick_refused_says_relink() {
        for e in [ApiError::Http(403), ApiError::Refused(403, "no".into())] {
            assert!(pick_failure(&e).contains("重新連結"));
        }
        assert!(!pick_failure(&ApiError::Http(500)).contains("重新連結"));
    }

    // mutation：拿掉 loose_outline → 壞草稿連現行課綱都打不開；拿掉 preview → 草稿的節可以選來上；
    // outline(false) 先回草稿 → 現行被蓋掉
    #[test]
    fn 草稿_另外看_不能選節_壞的不拖累現行() {
        let one = |t: &str| {
            serde_json::json!([{"title": t, "levels": [{"name": "入門", "chapters": [
                {"title": "章", "sections": [{"key": "k1", "title": "節", "pages": ["p"]}]}]}]}])
        };
        let of = |v| serde_json::from_value::<Syllabus>(v).unwrap();
        let s = of(serde_json::json!({
            "active": {"tracks": one("舊")},
            "draft": {"id": 7, "by": "teacher-ko", "status": "ready", "outline": {"tracks": one("新")}, "warnings": ["a"]}}));
        assert_eq!(s.outline(false).unwrap().tracks[0].title, "舊");
        let d = s.outline(true).unwrap();
        assert_eq!(d.tracks[0].title, "新");
        let pick = |a: &Active| a.detail(&map_of(&a.tracks, 600.), 0).unwrap().sections[0].pick;
        assert_eq!((pick(s.outline(false).unwrap()), pick(d)), (true, false));
        let dr = s.draft_shown().unwrap();
        assert_eq!(dr.approvable(), Some(7));
        assert_eq!(
            dr.headline(),
            "新課綱由老師排（角色自報），你核可後才會照它上"
        );
        // 上次存的那份：草稿拿掉（不能拿舊的去按核可），現行的留著
        let old = s.only_current().unwrap();
        assert!(old.current().is_some() && old.draft.is_none());
        // 還沒有現行的：直接看草稿；檢查沒過的看得到、不能核可
        let s = of(
            serde_json::json!({"active": null, "draft": {"id": 8, "status": "needs_redo",
            "outline": {"tracks": one("新")}, "problems": ["1", "2", "3", "4", "5", "6", "7"]}}),
        );
        assert!(s.outline(false).unwrap().preview);
        let dr = s.draft_shown().unwrap();
        assert_eq!((dr.approvable(), dr.remarks().count()), (None, 7));
        assert!(s.only_current().is_none());
        // 還在排的不給看；缺欄位的當沒有，現行照樣打得開
        for d in [
            serde_json::json!({"id": 9, "status": "building", "outline": {"tracks": one("半份")}}),
            serde_json::json!({"id": 9, "status": "needs_redo", "outline": {"tracks": [{"levels": 3}]}}),
        ] {
            let s = of(serde_json::json!({"active": {"tracks": one("舊")}, "draft": d}));
            assert!(s.draft_shown().is_none());
            assert_eq!(s.outline(true).unwrap().tracks[0].title, "舊");
        }
    }

    #[test]
    fn 沒核可成_說得出下一步() {
        let e = ApiError::Refused(409, "草稿還沒排完".into());
        assert_eq!(approve_failure(&e, false), "沒有核可：草稿還沒排完");
        assert!(approve_failure(&e, true).contains("換了一份"));
        assert!(approve_failure(&ApiError::Http(403), false).contains("重新連結"));
    }

    #[test]
    fn 全部核可_兩科以上才有那一句_不能核可的寫原因() {
        let roster = |d: [bool; 3]| -> Roster {
            let t = |i: usize| serde_json::json!({"topic": "T", "draft": d[i]});
            serde_json::from_value(serde_json::json!({"tutors": {"a": t(0), "b": t(1), "c": t(2)}}))
                .unwrap()
        };
        assert_eq!(roster([true, false, false]).drafts_line(), None);
        assert_eq!(
            roster([true, false, true]).drafts_line().unwrap(),
            "2 科課綱等你核可"
        );
        let one = serde_json::json!([{"title": "線", "levels": [{"name": "入門", "chapters": [
            {"title": "章", "sections": [{"key": "k", "title": "節", "pages": ["p"]}]}]}]}]);
        let of = |v: serde_json::Value| {
            let p = Pending::new("a", "國文", Ok(serde_json::from_value(v).unwrap()));
            (p.id, p.note)
        };
        let d = |st: &str| serde_json::json!({"id": 7, "status": st, "outline": {"tracks": one}});
        assert_eq!(
            of(serde_json::json!({"draft": d("ready")})),
            (Some(7), None)
        );
        let both = of(serde_json::json!({"active": {"tracks": one}, "draft": d("ready")}));
        assert_eq!(both, (Some(7), Some("會換掉現行的課綱".into())));
        let (id, why) = of(serde_json::json!({"draft": d("needs_redo")}));
        assert!(id.is_none() && why.unwrap().contains("檢查沒過"));
        assert!(of(serde_json::json!({})).1.unwrap().contains("沒有"));
        let e = Pending::new("a", "國文", Err(ApiError::Http(500)));
        assert!(e.id.is_none() && e.note.unwrap().contains("讀不到"));
    }

    #[test]
    fn 全部核可_一科沒成功不擋後面的() {
        use crate::api::tests::{client, reply, serve_many};
        let p = |t: &str, id| Pending {
            tutor: t.into(),
            name: t.to_uppercase(),
            id,
            note: None,
        };
        let empty = || reply("200 OK", "", b"{}");
        let out = r#"{"detail": {"code": "ai_out", "words": "AI 額度用完了"}}"#;
        let out = || reply("409 Conflict", "", out.as_bytes());
        let (base, h) = serve_many(vec![
            reply("200 OK", "", br#"{"queued": true}"#),
            empty(),
            out(),
            empty(),
            reply("200 OK", "", br#"{"queued": false}"#),
            empty(),
            out(),
            empty(),
            // 後端不在，網頁伺服器回一張網頁
            reply("200 OK", "", b"<!doctype html>"),
            empty(),
        ]);
        // 沒有 id 的不送
        let l = [
            p("a", Some(1)),
            p("x", None),
            p("b", Some(2)),
            p("c", Some(3)),
            p("d", Some(4)),
            p("e", Some(5)),
        ];
        let got = client(&base).approve_all(&l).unwrap();
        let sent = h.join().unwrap();
        assert!(sent[0].contains("/knowledge/agents/tutor/a/syllabus/approve"));
        assert!(sent[2].contains("\"draft_id\": 2"));
        assert_eq!(
            sent_lines(&got),
            [
                (
                    "2 科沒核可（B、D）：AI 額度用完了。要再按一次".to_owned(),
                    false
                ),
                (
                    "1 科沒核可（E）：伺服器沒有回結果，等一下再試。要再按一次".to_owned(),
                    false
                ),
                ("核可了 2 科：A、C".to_owned(), true),
            ]
        );
        // 金鑰失效：停在那一科，回登入
        let (base, h) = serve_many(vec![reply("401 Unauthorized", "", b"")]);
        let r = client(&base).approve_all(&l);
        assert!(matches!(r, Err(ApiError::Unauthorized)));
        assert_eq!(h.join().unwrap().len(), 1);
    }

    #[test]
    fn map_places_chapters_and_draws_only_real_prereqs() {
        let m = map_of(&outline(), f32::INFINITY);
        assert_eq!(m.nodes.len(), 4);
        assert_eq!(m.node_w, 300.); // 兩欄 → 寬欄
                                    // 窄的時候欄縮到剛好放得下，再窄就停在最窄
        assert_eq!(map_of(&outline(), 600.).w, 600.);
        assert_eq!(map_of(&outline(), 100.).node_w, MIN_COL - GAP_X);
        // 同一排同一欄由上往下疊
        assert_eq!(m.nodes[0].x, m.nodes[1].x);
        assert_eq!(m.nodes[1].y - m.nodes[0].y, NODE_H + GAP_Y);
        // 第二排在第一排下面
        assert!(m.rows[1].y >= m.rows[0].y + m.rows[0].h);
        let e: Vec<(usize, usize, bool)> =
            m.edges.iter().map(|e| (e.from, e.to, e.cross)).collect();
        // 雙母音←單母音 緊接在前、不畫；連音←單母音 隔一章要畫；
        // 子音整條←母音入門的最後一章（雙母音）；平音←連音（跨線）；別位老師、沒有的章不畫
        assert_eq!(e, vec![(0, 2, false), (1, 3, true), (2, 3, true)]);
    }

    #[test]
    fn 點開一章_前後章_理由_節的狀態() {
        let mut a = Active {
            tracks: outline(),
            target: Some("a1".into()),
            ..Active::default()
        };
        a.tracks[0].levels[1].chapters[0].sections = serde_json::from_value(serde_json::json!([
            {"key": "c1", "title": "連讀", "pages": ["p"], "needs": ["a1"]}]))
        .unwrap();
        a.why = Some(HashMap::from([(
            "母音|連音>子音|平音".into(),
            "平音要先會連讀".into(),
        )]));
        let m = map_of(&a.tracks, f32::INFINITY);
        // 單母音：前面沒有；後面＝緊接的雙母音（沒畫線）＋連音
        let around =
            |id| -> Vec<(usize, usize)> { m.links(id).iter().map(|e| (e.from, e.to)).collect() };
        assert_eq!(around(0), [(0, 1), (0, 2)]);
        // 平音在另一條線，排在前面那格（連音）不是因為緊接，是課綱真的有寫
        assert_eq!(around(3), [(1, 3), (2, 3)]);
        let d = a.detail(&m, 2).unwrap();
        assert_eq!(d.place, "母音 · 進階 · 第 1 章");
        // 沒有老師的話時用課綱的「哪一節用到哪一節」；有就用老師的
        assert_eq!(d.before[1].why.as_deref(), Some("「連讀」會用到「ㅏ」"));
        assert_eq!(d.after[0].why.as_deref(), Some("平音要先會連讀"));
        assert_eq!(d.sections[0].label(), "先修還沒過關");
        // 點「要先上」跳到地圖第 0 格那一節
        let (at, key, name) = d.sections[0].wait.clone().unwrap();
        assert_eq!((at, key.as_str()), (0, "a1"));
        assert!(name.ends_with("1.1 ㅏ"), "{name}");
        // 先修沒過也能選；已經是下一堂、沒有教材的不給選
        assert!(d.sections[0].pick);
        let first = &a.detail(&m, 0).unwrap().sections[0];
        assert!(first.next && !first.pick);
        a.tracks[0].levels[1].chapters[0].sections[0].pages.clear();
        assert!(!a.detail(&m, 2).unwrap().sections[0].pick);
        a.tracks[0].levels[1].chapters[0].sections[0].pages = vec!["p".into()];
        a.state.insert("a1".into(), SectionState { passed: true });
        assert_eq!(a.detail(&m, 2).unwrap().sections[0].label(), "可以上課");
        assert!(a.detail(&m, 2).unwrap().sections[0].wait.is_none());
        assert!(a.detail(&m, 99).is_none());
    }

    #[test]
    fn 攤開只推後面的排() {
        let mut m = map_of(&outline(), f32::INFINITY);
        let (y0, y1, h) = (m.nodes[0].y, m.nodes[3].y, m.h);
        assert_eq!(m.open_gap(0, 100.), m.rows[0].y + m.rows[0].h);
        assert_eq!((m.nodes[0].y, m.nodes[3].y, m.h), (y0, y1 + 100., h + 100.));
        assert_eq!(m.rows[1].y, m.rows[0].y + m.rows[0].h + 100.);
    }

    #[test]
    fn seg_prefers_passed_then_backend_fill_then_pages() {
        let tracks = outline();
        let c = &tracks[0].levels[0].chapters[0];
        let mut a = Active {
            tracks: tracks.clone(),
            ..Active::default()
        };
        assert_eq!(a.segs(c), vec![Seg::Ready, Seg::None]);
        a.books.push(Book {
            title: "韓文".into(),
            status: "library".into(),
        });
        assert_eq!(a.segs(c)[1], Seg::Book);
        a.fill.insert("a2".into(), "thin".into());
        a.state.insert("a1".into(), SectionState { passed: true });
        assert_eq!(a.segs(c), vec![Seg::Passed, Seg::Thin]);
        assert_eq!(chapter_state(&a.segs(c)), ChapterState::Open);
        assert_eq!(chapter_state(&[Seg::Passed]), ChapterState::Done);
        assert_eq!(chapter_state(&[]), ChapterState::Waiting);
    }

    #[test]
    fn roster_orders_by_college_then_rest() {
        let r: Roster = serde_json::from_value(serde_json::json!({
          "tutors": {"ko": {"topic": "韓文"}, "zz": {"topic": "?"}, "lingo": {"topic": "英文"}, "aa": {"topic": "?"}},
          "colleges": [{"id": "lang", "name": "語言", "order": ["lingo", "listen", "ko"]}]
        }))
        .unwrap();
        assert_eq!(r.ordered(), vec!["lingo", "ko", "aa", "zz"]);
    }

    #[test]
    fn 老師的說明_理由先寫_停著照講() {
        let syl = |why: serde_json::Value, guide: serde_json::Value| {
            let mut a: Active =
                serde_json::from_value(serde_json::json!({"why_state": why, "guide": guide}))
                    .unwrap();
            a.tracks = outline();
            Syllabus {
                active: Some(a),
                ..Syllabus::default()
            }
        };
        let g = |missing: usize, running: bool| {
            serde_json::json!({"intro": {}, "state": {"total": 4, "written": 4 - missing, "missing": missing,
                "dropped": 0, "advice_stale": false, "running": running}})
        };
        // 舊後端：什麼都不講
        assert!(syl(serde_json::json!(null), serde_json::json!(null))
            .teacher_words()
            .is_none());
        // 理由還沒寫完：先寫理由
        let w = syl(
            serde_json::json!({"total": 3, "written": 0, "missing": 3, "running": false}),
            g(4, false),
        )
        .teacher_words()
        .unwrap();
        assert_eq!(w.ask, Some(Write::Why));
        assert!(
            w.lines[0].contains("其中 3 對老師還沒寫理由"),
            "{:?}",
            w.lines
        );
        assert!(w.lines[1].contains("還沒寫 4 章"));
        // 理由都有了、介紹沒寫：寫介紹
        let w = syl(
            serde_json::json!({"total": 3, "written": 2, "missing": 0, "running": false}),
            g(2, false),
        )
        .teacher_words()
        .unwrap();
        assert_eq!(w.ask, Some(Write::Guide));
        assert!(w.lines[0].contains("寫了理由的有 2 對"));
        // 正在寫：不給鈕；老師停著照講
        let w = syl(
            serde_json::json!({"total": 3, "written": 1, "missing": 2, "running": true,
                "stopped": "暫停中，12/20（日）09:00 開始 · 額度用完"}),
            g(4, false),
        )
        .teacher_words()
        .unwrap();
        assert_eq!(w.ask, None);
        assert!(w.lines[0].contains("問過 1／3 對"));
        assert_eq!(
            w.lines.last().unwrap(),
            "老師暫停中，12/20（日）09:00 開始（額度用完）。寫到一半的會停在這裡，到時候自己接著寫。"
        );
        // 都寫好：只講，不給鈕
        let w = syl(
            serde_json::json!({"total": 3, "written": 3, "missing": 0, "running": false}),
            g(0, false),
        )
        .teacher_words()
        .unwrap();
        assert_eq!((w.ask, w.lines.len()), (None, 2));
    }

    #[test]
    fn 排課綱那一列_第一次_接著排_重排() {
        let syl = |v: serde_json::Value| -> Syllabus { serde_json::from_value(v).unwrap() };
        assert_eq!(syl(serde_json::json!({})).draft_keys(), [DraftKey::First]);
        let stopped = syl(
            serde_json::json!({"draft": {"status": "stopped", "note": "多一點會話", "error": "逾時"}}),
        );
        assert_eq!(stopped.draft_keys(), [DraftKey::Resume, DraftKey::Redo]);
        assert_eq!(stopped.resume_note().as_deref(), Some("多一點會話"));
        assert!(stopped.draft_text().unwrap().contains("（逾時）"));
        assert!(
            syl(serde_json::json!({"draft": {"status": "building"}, "building": true}))
                .draft_keys()
                .is_empty()
        );
        let mut a = Active {
            tracks: outline(),
            ..Active::default()
        };
        a.preview = false;
        let mut s = Syllabus {
            active: Some(a),
            ..Syllabus::default()
        };
        assert_eq!(s.draft_keys(), [DraftKey::Redo]);
        assert!(s.draft_text().is_none());
        s.draft = Some(
            serde_json::from_value(
                serde_json::json!({"status": "building", "progress": "第 2 條線"}),
            )
            .unwrap(),
        );
        assert_eq!(
            s.draft_text().unwrap(),
            "老師正在排新課綱：第 2 條線…（十幾分鐘到四十分鐘，可以先離開）"
        );
        assert_eq!(draft_note("  "), None);
        assert_eq!(
            draft_note(&"字".repeat(400)).unwrap().chars().count(),
            NOTE_MAX
        );
    }

    #[test]
    fn 太淺的節_卡在哪_能按的() {
        let thin = |v: serde_json::Value| serde_json::from_value::<Thin>(v).unwrap().row().unwrap();
        let r = thin(
            serde_json::json!({"state": "proposed", "book": "On Food", "who": "料理編纂",
            "start_id": 7, "needs": ["梅納反應的溫度"]}),
        );
        assert!(
            r.line.contains("《On Food》") && r.line.contains("開始重讀"),
            "{}",
            r.line
        );
        assert_eq!(r.needs, ["梅納反應的溫度"]);
        assert_eq!(r.start.as_ref().map(|s| (s.0, s.1)), Some((7, "開始重讀")));
        assert!(r.refill.is_none());
        // 名額用完：可以不等名額現在就請；book 是 null 也照樣畫
        let r = thin(serde_json::json!({"state": "capped", "book": null}));
        assert_eq!(r.refill.unwrap().0, "現在就請編纂重讀（不等每週名額）");
        assert!(r.start.is_none());
        // 遊戲：等你按「去 game8 查」；編纂停著時提醒
        let r = thin(
            serde_json::json!({"state": "web", "web_status": "proposed", "start_id": 3,
            "wait": "暫停中 · 額度用完"}),
        );
        assert!(r.line.contains("暫停中（額度用完）"), "{}", r.line);
        let (_, label, said) = r.start.unwrap();
        assert_eq!(label, "去 game8 查");
        assert!(said.contains("暫停中"));
        // 不認得、又沒寫淺在哪的不畫
        assert!(
            serde_json::from_value::<Thin>(serde_json::json!({"state": "?"}))
                .unwrap()
                .row()
                .is_none()
        );
    }

    #[test]
    fn 重備這一堂_教材更新或還留問題才給() {
        let mut a = Active {
            tracks: outline(),
            ..Active::default()
        };
        let m = map_of(&a.tracks, f32::INFINITY);
        let row = |a: &Active| a.detail(&m, 0).unwrap().sections[0].clone();
        a.prepared.insert("a1".into(), "ready".into());
        assert_eq!(row(&a).rebuild, None);
        a.review = serde_json::from_value(
            serde_json::json!({"a1": {"left": [], "teaching": [{"verdict": "沒有"}]}}),
        )
        .unwrap();
        assert_eq!(
            row(&a).rebuild,
            Some(Rebuild::Go {
                started: false,
                outdated: false
            })
        );
        // 編纂正在補這一節：先不用按
        a.thin = serde_json::from_value(serde_json::json!({"a1": {"state": "queued"}})).unwrap();
        assert_eq!(row(&a).rebuild, Some(Rebuild::Held));
        assert!(row(&a).opens());
        a.outdated.push("a1".into());
        a.started.push("a1".into());
        assert_eq!(
            row(&a).rebuild,
            Some(Rebuild::Go {
                started: true,
                outdated: true
            })
        );
        a.prepared.insert("a1".into(), "preparing".into());
        assert_eq!(row(&a).rebuild, None);
    }

    #[test]
    fn url_seg_keeps_only_safe_chars() {
        assert_eq!(url_seg("ko"), "ko");
        assert_eq!(url_seg("../x?y=1"), "xy1");
    }
}
