//! Natasha 對話（設計稿 v5 §5）：打網頁 /knowledge/agents/chief 同一組端點，桌面和 Android 共用。
//!
//! 一輪：（按住說話 → `listen` 轉成字）→ `say` 拿 job → 一直問 `live` 拿寫到哪（多久再問見 [`crate::typing::ask_again`]）→ 不是 pending／running 就 `finish`。
//! 寫出來的字由 [`Speech`] 切句，一句一句 `tts`（audio/L16）念；念稿中再說話就 `interrupt`。
//! App 只帶「在看什麼」的 id 和位置（[`Seeing`]），書的原文、選的字只放 `selection`，不拼進對話本文。
//! 金鑰要有 natasha scope（而且帳號是管理員）；聽寫、念稿 GPU 掛了回 503，畫面改打字，不送外部語音服務。

use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::io::Read;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use ureq::http::Response;
use ureq::Body;

/// 切句、聽寫的聲音格式在 common（跟 qt-app 同一份）
pub use common_voice::speech::{
    chunks, rms, to_listen, wav, Speech, LISTEN_MAX, LISTEN_RATE, RECORD_MAX_S, TTS_MAX,
};
pub(crate) use common_voice::speech::{dest, speakable, Dest};

use crate::api::{check, check_detail, hurry, ApiError, Client, Result, BRISK};
use crate::picture::Picture;
use crate::typing::{held, hold, waited};
use crate::voices::{Voiced, Voices};
use common_pad::carry::Wrote;

/// 對話串裡 Natasha 那一方的 `from`（後端 runs.MANAGER_KEY）
pub const NATASHA: &str = "manager.chief";
/// 一句話的上限（後端 SAY_MAX）
pub const SAY_MAX: usize = 2000;
/// 整份字幕的上限（後端 SeenMedia.transcript）
pub const TRANSCRIPT_MAX: usize = 40_000;
/// 晶片頁開著的內容的上限（後端 SeenChip.text，#838）
pub const CHIP_TEXT_MAX: usize = 24_000;

/// 聽寫從連線到拿到字最多等多久（平常 1–3 秒）：上傳到一半斷線、GPU 在忙都算，過了請他重說或打字
const LISTEN_WAIT: Duration = Duration::from_secs(30);
/// 一直聊的一句最多等多久
const LIVE_WAIT: Duration = Duration::from_secs(12);
/// 上面那個時間到、網路不通時給人看的
pub const LISTEN_LOST: &str = "等太久沒聽到，再說一次，或用打字";
/// 對話串鍵的上限（後端 view.TOPIC_MAX，超過整個 say 會被 422）
pub const TOPIC_MAX: usize = 80;
/// 晶片頁開的檔不屬於任何設計、範例時的設計名（電腦版 chip_at）
pub const LOCAL_DESIGN: &str = "本機檔";
/// 設計名的上限（後端 SeenChip.design）
pub const DESIGN_MAX: usize = 64;
/// 選了設計但沒開檔、又不知道它有哪些檔時的檔名（後端檔名必填）
pub const NO_FILE: &str = "（沒開檔）";
/// 模型檔下載上限（現在約 17MB）
pub const MAX_AVATAR_BYTES: u64 = 64 * 1024 * 1024;

/// 「在看什麼」（後端 chief.Seeing）：只帶 id 和位置；送出前 [`Seeing::fit`] 照後端的長度上限截
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Seeing {
    /// library | reader | media | wiki | trend | chip | natasha | classroom
    pub screen: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub book: Option<BookAt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media: Option<MediaAt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wiki: Option<WikiAt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trend: Option<TrendAt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chip: Option<ChipAt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lesson: Option<LessonAt>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub visible: Vec<String>,
}

/// 聽寫時帶的「他在看哪一頁」（#778）：後端拿那頁的專有名詞當提示，latch 才不會聽成 ledge。
/// 跟 Natasha 說帶 topic，問老師帶老師和哪一張；沒開著東西就都不帶
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HearAt {
    topic: Option<String>,
    tutor: Option<String>,
    slide_key: Option<String>,
}

impl HearAt {
    /// 跟她說話：哪一串同 [`Client::say`]。本機開的檔不帶（那一串的名字就是檔名，不能送出去）
    pub fn natasha(seeing: Seeing) -> HearAt {
        let seeing = seeing.fit();
        let local = (seeing.chip.as_ref()).is_some_and(|c| c.design == LOCAL_DESIGN);
        HearAt {
            topic: seeing.topic().filter(|_| !local),
            ..Default::default()
        }
    }

    /// 問老師：同舉手送的那兩個
    pub fn teacher(at: Option<LessonAt>) -> HearAt {
        at.map_or_else(HearAt::default, |l| HearAt {
            topic: None,
            tutor: Some(l.tutor),
            slide_key: Some(l.slide_key),
        })
    }

    /// 要送的欄位；控制字元拿掉（換行會弄壞 multipart），空的不送
    fn fields(&self) -> Vec<(&'static str, String)> {
        [
            ("topic", &self.topic),
            ("tutor", &self.tutor),
            ("slide_key", &self.slide_key),
        ]
        .into_iter()
        .filter_map(|(k, v)| {
            let v: String = v.as_ref()?.chars().filter(|c| !c.is_control()).collect();
            (!v.is_empty()).then_some((k, v))
        })
        .collect()
    }
}

/// 上課畫面（後端 SeenLesson，#778）：哪位老師、哪一張（同舉手的 slide_key）、正在講第幾句（0 起算）、這張板書的字（同舉手）；課的其他內容由後端照 id 讀
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct LessonAt {
    pub tutor: String,
    pub slide_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sentence: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<String>,
    /// 他現在看到的板書（[`crate::hand::slide_text`]），最多 2000 字
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct BookAt {
    pub id: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cfi: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct MediaAt {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<String>,
    /// 整份字幕，整理重點才帶
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct WikiAt {
    pub slug: String,
    /// 捲到哪一小節（[`crate::wiki_read::place`]，名字同後端 split_sections 的 title）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct TrendAt {
    pub tab: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
}

impl LessonAt {
    /// 哪一堂課：`slide_key` 冒號前那個數字（[`crate::hand::slide_key`]；還沒有課是 0）
    fn lesson_id(&self) -> Option<u64> {
        (self.slide_key.split_once(':')?.0.parse().ok()).filter(|id| *id > 0)
    }
}

/// 晶片頁開著的檔（後端 SeenChip）：設計名、檔名、亮的那行、波形游標時間、勾著的圖層，
/// 內容寫成字放 `text`（`chip_text`；波形、電路圖、版圖、本機的檔後端讀不到）
#[derive(Clone, Default, Serialize, PartialEq)]
pub struct ChipAt {
    pub design: String,
    pub file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<String>,
    /// 波形游標的模擬時間，照波形的單位寫好（`wave::fmt_time`，例 "125 ns"）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wave_at: Option<String>,
    /// 版圖勾著顯示的圖層名
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// `text` 是他自己正在寫的（程式練習、自己寫 Verilog），不是範例的檔：只有 [`ChipAt::writing`] 會設
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub mine: bool,
    /// LLM 全圖開著哪一課（課的 key）：「這課」照畫面，不照進度記到哪（#778）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lesson: Option<String>,
}

/// 內容和選的字只印幾個字：裡面有他自己寫的，不能進 log
impl std::fmt::Debug for ChipAt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let n = |s: &Option<String>| s.as_ref().map(|s| s.chars().count());
        f.debug_struct("ChipAt")
            .field("design", &self.design)
            .field("file", &self.file)
            .field("line", &self.line)
            .field("selection", &n(&self.selection))
            .field("wave_at", &self.wave_at)
            .field("layers", &self.layers)
            .field("text", &n(&self.text))
            .field("mine", &self.mine)
            .field("lesson", &self.lesson)
            .finish()
    }
}

impl ChipAt {
    /// 他問的那一次：帶上框裡正在寫的字。空的、超過送出上限的不帶（[`writing_hint`] 會說）；
    /// 只算是哪一串的時候不要用這支
    pub fn writing(design: String, file: String, code: &str) -> ChipAt {
        ChipAt {
            design,
            file,
            text: crate::write::check(code).is_ok().then(|| code.to_owned()),
            mine: true,
            ..Default::default()
        }
    }
}

/// 問的地方寫的那句：會不會帶上他正在寫的程式（框是空的就不用說）
pub fn writing_hint(code: &str) -> Option<&'static str> {
    if code.trim().is_empty() {
        None
    } else if crate::write::check(code).is_ok() {
        Some("問她時會帶上你正在寫的程式")
    } else {
        Some("程式太長，問她時不會帶上（最多 300 行、8 KB）")
    }
}

/// 太長的一行拆成幾條，[`Seeing::fit`] 才不會截掉後面
pub(crate) fn fold(say: Vec<String>) -> Vec<String> {
    let cut = |s: String| {
        let c: Vec<char> = s.chars().collect();
        c.chunks(VISIBLE_CHARS)
            .map(|c| c.iter().collect())
            .collect::<Vec<String>>()
    };
    say.into_iter().flat_map(cut).collect()
}

/// 送後端的設計名：超過 [`DESIGN_MAX`] 的（沒登記的範例拿標題當設計名）留前面，後面接整個名字的雜湊：
/// 前面一樣的長標題不會撞成同一串對話。沒超過就原樣
pub fn design_key(name: &str) -> Cow<'_, str> {
    if name.chars().count() <= DESIGN_MAX {
        return Cow::Borrowed(name);
    }
    // FNV-1a：同一個名字在哪台、哪一版算都一樣（對話串的鍵存在後端）
    let hash = name.bytes().fold(0x811c_9dc5_u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    let head: String = name.chars().take(DESIGN_MAX - 9).collect();
    Cow::Owned(format!("{head}…{hash:08x}"))
}

/// [`design_key`] 截過的名字拿去搜範例要用哪些字：只留前面那段原文
pub fn design_query(design: &str) -> &str {
    match design.rsplit_once('…') {
        Some((head, hash))
            if design.chars().count() == DESIGN_MAX
                && hash.len() == 8
                && hash.bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            head
        }
        _ => design,
    }
}

/// [`Seeing::visible`] 最多幾條、一條幾個字（後端的上限）
pub const VISIBLE_MAX: usize = 50;
const VISIBLE_CHARS: usize = 100;

fn cut(s: &mut Option<String>, max: usize) {
    if let Some(v) = s {
        cut_str(v, max);
    }
}

fn cut_str(v: &mut String, max: usize) {
    if let Some((i, _)) = v.char_indices().nth(max) {
        v.truncate(i);
    }
}

impl Seeing {
    /// 照後端 Seeing 的上限截（超過整個 say 會被 422）：selection 2000 字、cfi 太長就不帶、頁碼 1..=100000、
    /// slug 300、小節 200、晶片設計名 64（太長照 [`design_key`] 截）／檔名 200／行號 1..=1000000／游標時間 40／圖層 64 個各 60 字／內容 24000 字、visible 最多 50 個、每個截到 100 字（空的拿掉）；空的 id 拿掉整塊
    pub fn fit(mut self) -> Seeing {
        if let Some(b) = &mut self.book {
            cut(&mut b.selection, SAY_MAX);
            if b.cfi.as_ref().is_some_and(|c| c.chars().count() > 500) {
                b.cfi = None;
            }
            b.page = b.page.filter(|p| (1..=100_000).contains(p));
        }
        self.book = self.book.filter(|b| b.id >= 1);
        if let Some(m) = &mut self.media {
            cut(&mut m.selection, SAY_MAX);
            cut(&mut m.transcript, TRANSCRIPT_MAX);
            m.position_ms = m.position_ms.map(|p| p.clamp(0, 86_400_000));
        }
        self.media = self
            .media
            .filter(|m| (1..=64).contains(&m.id.chars().count()));
        if let Some(w) = &mut self.wiki {
            cut(&mut w.selection, SAY_MAX);
            cut(&mut w.anchor, 200);
            w.anchor = w.anchor.take().filter(|a| !a.trim().is_empty());
        }
        self.wiki = self
            .wiki
            .filter(|w| (1..=300).contains(&w.slug.chars().count()));
        if let Some(t) = &mut self.trend {
            cut(&mut t.report, 200);
        }
        self.trend = self
            .trend
            .filter(|t| (1..=40).contains(&t.tab.chars().count()));
        if let Some(c) = &mut self.chip {
            cut(&mut c.selection, SAY_MAX);
            cut(&mut c.text, CHIP_TEXT_MAX);
            if let Cow::Owned(d) = design_key(&c.design) {
                c.design = d;
            }
            // 本機的檔不能借這個標記說成是他寫的
            c.mine &= c.design != LOCAL_DESIGN;
            c.line = c.line.filter(|l| (1..=1_000_000).contains(l));
            c.wave_at = (c.wave_at.take()).filter(|w| (1..=40).contains(&w.chars().count()));
            c.layers.retain(|l| (1..=60).contains(&l.chars().count()));
            c.layers.truncate(64);
        }
        self.chip = self
            .chip
            .filter(|c| !c.design.is_empty() && (1..=200).contains(&c.file.chars().count()));
        if let Some(l) = &mut self.lesson {
            cut(&mut l.selection, SAY_MAX);
            cut(&mut l.text, SAY_MAX);
            l.sentence = l.sentence.filter(|n| *n <= 10_000);
        }
        self.lesson = self.lesson.filter(|l| {
            (1..=32).contains(&l.tutor.chars().count())
                && (1..=64).contains(&l.slide_key.chars().count())
        });
        self.visible.retain(|v| !v.trim().is_empty());
        self.visible.truncate(VISIBLE_MAX);
        for v in &mut self.visible {
            cut_str(v, VISIBLE_CHARS);
        }
        self
    }

    /// 這句話歸哪一串對話（#870，後端 say 的 topic）：每個在看的東西一串、前文不混。
    /// 晶片照範例（同範例的原始碼、波形、電路圖、版圖同一串），本機開的檔照檔名；Wiki 照頁、書照 id、影片照 id；
    /// 上課照那一堂的 id（換投影片還是同一串）；其他（Natasha 自己那頁、書庫列表、熱門列表）是一般那串（None）。先 [`Seeing::fit`] 過再叫
    pub fn topic(&self) -> Option<String> {
        let t = if let Some(c) = &self.chip {
            match c.design.as_str() {
                LOCAL_DESIGN => format!("chip:{LOCAL_DESIGN}/{}", c.file),
                d => format!("chip:{d}"),
            }
        } else if let Some(w) = &self.wiki {
            format!("wiki:{}", w.slug)
        } else if let Some(b) = &self.book {
            format!("book:{}", b.id)
        } else if let Some(m) = &self.media {
            format!("media:{}", m.id)
        } else {
            let id = self.lesson.as_ref().and_then(LessonAt::lesson_id)?;
            format!("class:{id}")
        };
        // 後端鍵 ≤80 字、不收控制字元（超過或帶了整句 422）：拿掉控制字元再截
        Some(
            t.chars()
                .filter(|c| !c.is_control())
                .take(TOPIC_MAX)
                .collect(),
        )
    }
}

/// 晶片頁現在在做什麼：還沒說過話時列的那幾句跟著換
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Doing {
    #[default]
    Look,
    /// 動手題還沒答完
    Quiz,
    /// 動手題答完、解說出來了
    Told,
    /// 自己撥開關
    Play,
    /// 改數值看曲線
    Sweep,
    /// 在看「從原理推」「實際接」
    Leaf(crate::eda::Leaf),
    /// 自己寫 Verilog 跟標準答案比（他寫的字問的那一次才帶，見 [`ChipAt::writing`]）
    Write,
    /// 十二站
    Station,
}

/// 這一串還沒說過話時，列出來點了就問的幾句（電腦和手機同一份）；`page` 只有一般那串看
/// （`trend`、`media`、`library`、`classroom`，其他的給一般的三句），`doing` 只有晶片頁看
pub fn starters(topic: Option<&str>, page: &str, doing: Doing) -> &'static [&'static str] {
    match topic.and_then(|t| t.split_once(':')).map(|(k, _)| k) {
        None if page == "trend" => &[
            "這頁最值得看的是哪三則？為什麼？",
            "挑一則，用白話講給我聽",
            "哪幾則跟我最近在看的東西有關？",
        ],
        None if page == "media" => &[
            "接下來看哪一集比較好？為什麼？",
            "我最近看的那集，幫我複習重點",
            "從我看過的影片考我三題",
        ],
        None if page == "library" => &[
            "我最近在讀的書，幫我接著講重點",
            "接下來讀哪一本比較好？為什麼？",
            "從我讀過的內容考我三題",
        ],
        None if page == "classroom" => &[
            "我上次上到哪裡？",
            "今天先上哪一科比較好？",
            "從我上過的課考我三題",
        ],
        None => &[
            "我最近在讀的書，幫我接著講重點",
            "我的 Wiki 裡有哪些主題？",
            "從我讀過的內容考我三題",
        ],
        // LLM 頁的課、程式題、設計台、學習路都是這一串
        _ if (topic.and_then(|t| t.strip_prefix("chip:")))
            .is_some_and(|k| k == crate::journey::LLM || k == crate::llm::map::CHIP) =>
        {
            &[
                "這裡在講什麼？",
                "用數字算一個例子給我看",
                "給我一點提示，先不要說答案",
            ]
        }
        Some("chip") => match doing {
            Doing::Look => &[
                "這個設計在做什麼？",
                "帶我一步一步看懂它",
                "這裡最容易出錯的是哪裡？",
            ],
            Doing::Quiz => &[
                "給我一點提示，先不要說答案",
                "這一題在考什麼觀念？",
                "題目裡的詞是什麼意思？",
            ],
            Doing::Told => &[
                "為什麼是這個答案？",
                "從畫面上哪裡看得出來？",
                "再出一題類似的考我",
            ],
            Doing::Play => &[
                "照我撥的，接下來會怎樣？",
                "撥哪個開關最能看懂它？",
                "出一個任務讓我撥出來",
            ],
            Doing::Sweep => &[
                "這幾個旋鈕各會讓電路怎麼變？",
                "撥哪一個差最多？為什麼？",
                "出一個目標讓我撥出來",
            ],
            Doing::Leaf(crate::eda::Leaf::Derive) => &[
                "哪一步用了近似？為什麼可以這樣算？",
                "換一組數字，從頭算一次給我看",
                "什麼情況下這個公式就不能用了？",
            ],
            Doing::Leaf(crate::eda::Leaf::Hookup) => &[
                "我手上的零件規格不一樣，要怎麼換？",
                "量出來的數字不對，先查哪裡？",
                "哪一步最容易接錯？",
            ],
            Doing::Write => &[
                "這一題要從哪裡下手？",
                "給我一點提示，先不要說答案",
                "這幾個輸入輸出各是什麼意思？",
            ],
            Doing::Station => &["這一站在做什麼？", "這一站沒做好會怎樣？", "考我這一站兩題"],
        },
        Some(_) => &["這在講什麼？", "最重要的三點是什麼？", "考我三題"],
    }
}

/// 對話串上方寫在聊哪個（#870）：晶片寫範例名、Wiki 寫頁名（`name_of(種類, 鍵)` 找得到的話，找不到寫鍵）、
/// 本機檔寫檔名；上課、書、影片寫名字，找不到寫「這堂課」「這本書」「這支影片」
pub fn topic_label(topic: Option<&str>, name_of: impl Fn(&str, &str) -> Option<String>) -> String {
    let Some(t) = topic else {
        return "一般".into();
    };
    let (kind, key) = t.split_once(':').unwrap_or(("", t));
    match kind {
        "chip" => match key
            .strip_prefix(LOCAL_DESIGN)
            .and_then(|f| f.strip_prefix('/'))
        {
            Some(file) => file.into(),
            None => name_of(kind, key).unwrap_or_else(|| key.into()),
        },
        "wiki" if key == "index" => "Wiki 首頁".into(),
        "wiki" => name_of(kind, key).unwrap_or_else(|| key.into()),
        "book" => name_of(kind, key).unwrap_or_else(|| "這本書".into()),
        "media" => name_of(kind, key).unwrap_or_else(|| "這支影片".into()),
        "class" => name_of(kind, key).unwrap_or_else(|| "這堂課".into()),
        _ => key.into(),
    }
}

/// 人物的語氣從原文第 `at` 個字（不是 byte）起換成 `mood`，到下一筆為止；None 是平常的臉（#1043）
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoodAt {
    pub at: usize,
    #[serde(default)]
    pub mood: Option<String>,
}

/// 從 `text` 第 `byte` 個位元組起的那句用什麼語氣。前面的條列記號、空白、括號不算字，語氣標在它們後面也算這句的
pub fn mood_at(moods: &[MoodAt], text: &str, byte: usize) -> Option<String> {
    let rest = text.get(byte..)?;
    let first = byte + rest.find(char::is_alphanumeric).unwrap_or(0);
    let n = text[..first].chars().count();
    moods.iter().rev().find(|m| m.at <= n)?.mood.clone()
}

/// 對話串的一則（chief 頁的 `chat`；只收畫面用得到的）
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Line {
    pub id: i64,
    /// 她連著回的幾則後端接成一則時，第一則以外的 id（找某一則時也算這則）
    #[serde(default, deserialize_with = "crate::api::lenient")]
    pub ids: Vec<i64>,
    pub from: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub at: Option<String>,
    /// 出處：回答裡的 https 只有這些點得開（[`crate::spot::opens`]）
    #[serde(default, deserialize_with = "crate::api::lenient")]
    pub sources: Vec<crate::spot::Source>,
    /// 念到 body 哪裡換什麼語氣（[`mood_at`]）
    #[serde(default, deserialize_with = "crate::api::lenient")]
    pub moods: Vec<MoodAt>,
    /// 這句附的圖（#1073），照 id 拿（[`Client::picture`]）
    #[serde(
        default,
        rename = "attachments",
        deserialize_with = "crate::api::lenient"
    )]
    pub pictures: Vec<Picture>,
    /// 她這則畫的、從書或 Wiki 拿的那張圖（#778），畫在字的下面
    #[serde(default, deserialize_with = "crate::hand::drawn")]
    pub figure: Option<crate::lesson::Figure>,
    /// 交出去的任務有結果時才有（#1303）：哪一格、哪張卡、做到哪
    #[serde(default, deserialize_with = "crate::api::lenient_one")]
    pub from_label: Option<String>,
    #[serde(default, deserialize_with = "crate::api::lenient_one")]
    pub task: Option<i64>,
    #[serde(default, deserialize_with = "crate::api::lenient_one")]
    pub state: Option<String>,
    /// 她這則寫在板子上的（#1300）
    #[serde(default, deserialize_with = "crate::api::lenient_one")]
    pub board: Option<Wrote>,
}

impl crate::thread::Row for Line {
    fn id(&self) -> i64 {
        self.id
    }
    fn has(&self, id: i64) -> bool {
        self.id == id || self.ids.contains(&id)
    }
}

impl Line {
    pub fn hers(&self) -> bool {
        self.from == NATASHA
    }

    /// 任務的結果、那一格回的話（#1303）：不是她說的，也不是他說的
    pub fn result(&self) -> bool {
        self.from == "kit"
    }

    /// 結果那一行的開頭：「Nook 前端　#1310 做完了」
    pub fn result_head(&self) -> String {
        let who = self.from_label.as_deref().map(str::trim).unwrap_or("");
        let task = self.task.map_or(String::new(), |n| format!("#{n} "));
        let what = match self.state.as_deref() {
            Some("done") => "做完了",
            Some("returned") => "退回來了",
            Some("failed") => "沒開成",
            Some("opened") => "開好了",
            Some("reply") => "回你了",
            _ => "有新消息",
        };
        format!("{who}　{task}{what}").trim().to_owned()
    }
}

/// 收尾了，她最後沒有一則、也沒寫到半句的時候畫面講的話（不講看起來像沒送出，站長 12/18 23:25）
pub const NO_REPLY: &str = "她這輪沒回成（後端沒寫出字），再說一次試試";

/// 收尾後的對話串最後不是她、寫到的也是空的：後端那輪沒寫出字（失敗、逾時、找不到那輪）
pub fn no_reply(chat: &[Line], tail: &str) -> bool {
    tail.trim().is_empty() && !last_said(chat).is_some_and(Line::hers)
}

/// 他和她最後說的那句：任務結果隨時會插進來，不算
pub fn last_said(chat: &[Line]) -> Option<&Line> {
    chat.iter().rev().find(|l| !l.result())
}

/// 打開時要的：最近 30 則（舊的在前）和還在寫的那一輪
#[derive(Debug, Clone, Deserialize)]
pub struct Chat {
    #[serde(default)]
    pub chat: Vec<Line>,
    #[serde(default)]
    pub live: Option<LiveJob>,
    /// 可以選的口音、語調和上次選的（#1259）；沒有這欄的後端是 None
    #[serde(default, deserialize_with = "crate::api::lenient_one")]
    voice: Option<Voices>,
    /// 這一串裡談好、等他按的那張草稿（#1303）
    #[serde(default, deserialize_with = "crate::api::lenient_one")]
    pub draft: Option<crate::handoff::Draft>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LiveJob {
    pub job: Option<i64>,
    /// 哪一串的（一般那串是 null）；舊的後端沒有這欄，是 None
    #[serde(default, deserialize_with = "given")]
    topic: Option<Option<String>>,
}

/// 有給（null 也算）才是 Some
fn given<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Option<String>>, D::Error> {
    Option::deserialize(d).map(Some)
}

#[derive(Debug, Clone, Deserialize)]
pub struct Said {
    /// 你那一則的 id
    pub id: i64,
    /// None：排不進去，她下次醒來才回
    pub job: Option<i64>,
}

/// 他接著上一句又說了一句（#1474）：後端照這個決定一起回還是停掉，Natasha 和老師同一份。只送編號和數字，不送字
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Follow {
    /// 上一句她還沒寫出字：收回來跟這句一起回一次，以這句為準
    pub merge: bool,
    /// 上一則念到一半被他打斷
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cut: Option<Cut>,
}

/// 哪一則、他聽到第幾個字（原文的 Unicode 字元數，跟後端同一種算法）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Cut {
    pub job: i64,
    pub heard: usize,
}

impl Cut {
    /// `text` 念到第 `end` 個 byte
    pub fn at(job: i64, text: &str, end: usize) -> Self {
        let heard = text.get(..end).unwrap_or(text).chars().count();
        Self { job, heard }
    }
}

/// 這句怎麼說的
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct How {
    /// 用講的、等著聽回答：先回一句短的
    pub spoken: bool,
    pub follow: Follow,
}

impl From<bool> for How {
    fn from(spoken: bool) -> Self {
        Self {
            spoken,
            ..Self::default()
        }
    }
}

impl Follow {
    /// 沒什麼要說的就不帶
    pub(crate) fn some(self) -> Option<Self> {
        (self != Self::default()).then_some(self)
    }
}

/// `live/{job}` 和 `finish` 的回應
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Live {
    pub status: String,
    #[serde(default)]
    pub partial: String,
    /// 念到 partial 哪裡換什麼語氣（[`mood_at`]）
    #[serde(default, deserialize_with = "crate::api::lenient")]
    pub moods: Vec<MoodAt>,
    /// 她正在查的（搜尋字、在讀的頁）
    #[serde(default)]
    pub searching: Vec<String>,
    #[serde(default)]
    pub reading: Vec<String>,
    /// 她被額度擋住、這輪不會醒（後端 #6042，排隊／寫的時候才帶）
    #[serde(default)]
    pub paused: Option<Paused>,
    /// 她現在在做什麼（後端寫好的短句：「在看你的問題」「在查行情」）
    #[serde(default)]
    pub doing: Option<String>,
    /// 這份是第幾版：帶著它再問，後端等到有新的才回（[`crate::typing::hold`]）；不會等的後端沒有
    #[serde(default)]
    pub rev: Option<String>,
    /// 寫到這裡的圖（#778）：畫完整了才有，後面的字接著長
    #[serde(default, deserialize_with = "crate::hand::drawn")]
    pub figure: Option<crate::lesson::Figure>,
    /// 她寫在板子上的（#1300）
    #[serde(default, deserialize_with = "crate::api::lenient_one")]
    pub board: Option<Wrote>,
}

/// 後端寫好的一句（「暫停中，約…恢復」），照著顯示；reason、until 畫面用不到不收
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Paused {
    #[serde(default)]
    pub words: String,
}

impl Live {
    /// 等的時候「…」下面那一行：暫停中優先（不然看起來像沒送出），再來是在查什麼
    pub fn looking(&self) -> Option<String> {
        if let Some(p) = self.paused.as_ref().filter(|p| !p.words.is_empty()) {
            return Some(p.words.clone());
        }
        let l: Vec<&str> = self
            .searching
            .iter()
            .chain(&self.reading)
            .map(String::as_str)
            .collect();
        (!l.is_empty()).then(|| format!("在查：{}", l.join("、")))
    }

    /// 還沒有字的時候寫的那一行：在做什麼、過了幾秒。`live` 還沒拿到（剛送出）是 None
    pub fn waiting(live: Option<&Live>, secs: u64) -> String {
        match live.map(Live::busy) {
            None => waited("送出中", secs),
            Some((words, true)) => words,
            Some((doing, false)) => waited(&doing, secs),
        }
    }

    /// 她現在在做什麼；true：額度暫停的說明，照原樣寫、不數秒
    pub fn busy(&self) -> (String, bool) {
        if let Some(p) = self.paused.as_ref().filter(|p| !p.words.is_empty()) {
            return (p.words.clone(), true);
        }
        let doing = self
            .looking()
            .or_else(|| self.doing.clone().filter(|d| !d.is_empty()));
        let plain = match self.status.as_str() {
            "pending" => crate::typing::CALLING,
            "running" => "她在想",
            "missing" | "failed" | "cancelled" => "這次沒接上",
            _ => "正在收尾",
        };
        (doing.unwrap_or_else(|| plain.into()), false)
    }

    /// 還在排或在寫；其他（done、failed、cancelled、missing）都要 `finish` 收尾
    pub fn writing(&self) -> bool {
        matches!(self.status.as_str(), "pending" | "running")
    }

    /// 併到他後來說的那句一起回了（別台說的）：這一輪不會有字，不用收尾，去拿那一句的
    pub fn merged(&self) -> bool {
        self.status == "merged"
    }
}

/// 聽到的字，和聽語調像不像講完了（0 還沒、1 講完；日韓英才有，#1476）
pub type Heard = (String, Option<f32>);

/// 後端給的分數：0 到 1 的數字才收，別的（字串、true、超出範圍）當沒有
fn turn(v: &serde_json::Value) -> Option<f32> {
    let n = v.as_f64().filter(|n| (0.0..=1.0).contains(n))?;
    Some(n as f32)
}

impl Client {
    /// 對話串和還在寫的那一輪（`fields`：不必等後端把案件、報告整套算完）。`topic` 是 [`Seeing::topic`]：只拿那一串，None 是一般那串
    pub fn chat(&self, topic: Option<&str>) -> Result<Chat> {
        let mut q = vec![("fields", "chat,live,voice,draft".to_owned())];
        q.extend(topic.map(|t| ("topic", t.to_owned())));
        let mut c: Chat = self.get_brisk("/knowledge/agents/chief", &q, 5)?;
        self.voice().load(c.voice.take());
        // 後端給的是她正在寫的那一輪，不分哪一串：別串的不接進來
        c.live = (c.live).filter(|l| l.topic.as_ref().is_none_or(|t| t.as_deref() == topic));
        Ok(c)
    }

    /// 等草稿開成任務、做完時隔一陣子再拿一次。不帶 `live`：網站看到它就當他剛打開對話，會叫她一直空等
    pub fn chat_again(&self, topic: Option<&str>) -> Result<Chat> {
        let mut q = vec![("fields", "chat,draft".to_owned())];
        q.extend(topic.map(|t| ("topic", t.to_owned())));
        self.get_brisk("/knowledge/agents/chief", &q, 5)
    }

    /// 他打開她、開始要說話了：先叫醒她，隔很久沒聊的第一句少等幾秒。不等結果，後端自己擋重複
    pub fn wake(&self) {
        let _ = self.get_json::<Chat>("/knowledge/agents/chief", &[("fields", "live".to_owned())]);
    }

    /// `topic` 那一串裡 `id` 那則前後的一段（舊的在前）：字幕框要找的那則比最近拿回來的還早（#1211）。
    /// 那則不在這一串就是空的
    pub fn chat_around(&self, topic: Option<&str>, id: i64) -> Result<Vec<Line>> {
        let mut q = vec![("fields", "chat".to_owned()), ("around", id.to_string())];
        q.extend(topic.map(|t| ("topic", t.to_owned())));
        let mut c: Chat = self.get_json("/knowledge/agents/chief", &q)?;
        if !c.chat.iter().any(|l| l.id == id || l.ids.contains(&id)) {
            return Ok(Vec::new());
        }
        c.chat.sort_by_key(|l| l.id);
        Ok(c.chat)
    }

    /// 說一句；她還在回上一句的話怎麼辦看 [`Follow`]。`pictures` 是附的圖（[`Client::send_picture`] 給的 id），
    /// 每次送出前重新確認板子還在，板圖放最後；
    pub fn say(
        &self,
        text: &str,
        seeing: Seeing,
        pictures: &[i64],
        how: impl Into<How>,
        board: impl Fn() -> Option<(i64, serde_json::Value)>,
    ) -> Result<Said> {
        let text = text.trim();
        if text.is_empty() || text.chars().count() > SAY_MAX {
            return Err(ApiError::Parse(format!("一句要 1–{SAY_MAX} 字")));
        }
        let (seeing, how) = (seeing.fit(), how.into());
        let topic = seeing.topic();
        // 回應掉了會自己再送：後端看到同一個 key 回第一次那份，不會多一句、也不打斷正在回的
        let key = uuid::Uuid::new_v4().to_string();
        let body = || {
            let mut body = serde_json::json!({ "text": text, "context": seeing, "key": key, "can": [crate::handoff::CAN] });
            if let Some(t) = &topic {
                body["topic"] = serde_json::json!(t);
            }
            if how.spoken {
                body["spoken"] = true.into();
            }
            if let Some(f) = how.follow.some() {
                body["follow"] = serde_json::json!(f);
            }
            if let Some((id, data)) = board() {
                body["context"]["board"] = data;
                body["attachment_ids"] = pictures
                    .iter()
                    .copied()
                    .chain([id])
                    .collect::<Vec<_>>()
                    .into();
            } else if !pictures.is_empty() {
                body["attachment_ids"] = pictures.into();
            }
            body
        };
        self.post_brisk("/knowledge/agents/chief/say", body, check_detail)
    }

    /// 寫到哪；帶上次的 `rev`，後端等到有新的才回（最多 [`crate::typing::HOLD_SECS`] 秒）
    pub fn live(&self, job: i64, rev: Option<&str>) -> Result<Live> {
        let path = format!("/knowledge/agents/chief/live/{job}");
        self.get_brisk(&path, &hold(rev), held(rev))
    }

    /// 寫完了：存成一則，回最後的狀態
    pub fn finish(&self, job: i64) -> Result<Live> {
        let path = format!("/knowledge/agents/chief/live/{job}/finish");
        self.post_brisk(&path, crate::api::empty_object, check)
    }

    /// 打斷：還在排就取消，在寫就把寫到的存成一則（「（被你打斷）」）；打兩次沒關係
    pub fn interrupt(&self, job: i64) -> Result<()> {
        let path = format!("/knowledge/agents/chief/live/{job}/interrupt");
        let auth = self.bearer()?;
        self.brisk(BRISK, |agent, wait| {
            let req = agent.post(self.url(&path)).header("Authorization", &auth);
            check(hurry(req, wait).send_json(serde_json::json!({}))?).map(|_| ())
        })
    }

    /// 聽寫：16kHz 單聲道 WAV（[`wav`] 包好的）。聽寫沒開回 503，`detail.message` 是給他看的那句
    /// （`Refused(503, 那句)`）；字是空的才是沒說話
    pub fn listen(&self, wav: &[u8], at: &HearAt) -> Result<String> {
        Ok(self.listen_in(wav, at, LISTEN_WAIT)?.0)
    }

    /// 一直聊的一句：字和語調分數（[`Heard::turn`]）；等短一點；前面還有兩句在聽（429 busy）是 `None`，等一下只重送最新那句。
    /// 429 沒寫原因的是一分鐘講太多句，照錯誤算
    pub fn listen_live(&self, wav: &[u8], at: &HearAt) -> Result<Option<Heard>> {
        match self.listen_in(wav, at, LIVE_WAIT) {
            Err(ApiError::Refused(429, _)) => Ok(None),
            r => r.map(Some),
        }
    }

    /// 還不收 `at` 那幾個欄位的後端回 400：不帶再送一次，收了就記住，之後都不帶
    fn listen_in(&self, wav: &[u8], at: &HearAt, wait: Duration) -> Result<Heard> {
        let from = Instant::now();
        let at = match self.hear_plain.load(Ordering::Relaxed) {
            true => vec![],
            false => at.fields(),
        };
        let got = self.listen_with(wav, &at, wait);
        if at.is_empty() || !matches!(got, Err(ApiError::Http(400))) {
            return got;
        }
        // 兩次加起來還是等這麼久
        let got = self.listen_with(wav, &[], wait.saturating_sub(from.elapsed()));
        // 不帶也是 400：是聲音不對，不是欄位；斷線看不出來
        if !matches!(got, Err(ApiError::Http(400) | ApiError::Network(_))) {
            self.hear_plain.store(true, Ordering::Relaxed);
        }
        got
    }

    /// 沒回應（掉在路上）就換新連線再送一次，兩次加起來最多 `wait`；聽寫兩次沒關係
    fn listen_with(&self, wav: &[u8], at: &[(&str, String)], wait: Duration) -> Result<Heard> {
        let from = Instant::now();
        match self.listen_once(self.agent(), wav, at, wait * 2 / 5) {
            Err(ApiError::Network(_)) => {
                let left = wait.saturating_sub(from.elapsed());
                self.listen_once(self.fresh(), wav, at, left)
            }
            r => r,
        }
    }

    fn listen_once(
        &self,
        agent: &ureq::Agent,
        wav: &[u8],
        at: &[(&str, String)],
        wait: Duration,
    ) -> Result<Heard> {
        if wav.len() > LISTEN_MAX {
            return Err(ApiError::TooLarge(LISTEN_MAX as u64));
        }
        const B: &str = "nook-listen-7f3a9c";
        let mut body = String::new();
        for (k, v) in at {
            body +=
                &format!("--{B}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n");
        }
        body += &format!(
            "--{B}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"say.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
        );
        let mut body = body.into_bytes();
        body.extend_from_slice(wav);
        body.extend_from_slice(format!("\r\n--{B}--\r\n").as_bytes());
        let resp = agent
            .post(self.url("/knowledge/agents/listen"))
            .header("Authorization", self.bearer()?)
            .header("Content-Type", format!("multipart/form-data; boundary={B}"))
            .config()
            .timeout_global(Some(wait))
            .build()
            .send(&body[..])?;
        let mut resp = resp;
        if resp.status().as_u16() == 429 {
            let v = resp.body_mut().read_json::<serde_json::Value>();
            let busy = v.is_ok_and(|v| v["detail"]["reason"] == "busy");
            return Err(if busy {
                ApiError::Refused(429, "上一句還在聽，等一下再說".into())
            } else {
                ApiError::Http(429)
            });
        }
        if resp.status().as_u16() == 503 {
            let d = detail(&mut resp);
            let why = d["message"].as_str().map(str::trim).unwrap_or_default();
            return Err(if why.is_empty() {
                ApiError::Http(503)
            } else {
                ApiError::Refused(503, why.to_owned())
            });
        }
        let v: serde_json::Value = check(resp)?.body_mut().read_json()?;
        let text = v["text"].as_str().ok_or(ApiError::Http(502))?.to_owned();
        Ok((text, turn(&v["turn"])))
    }

    /// 念一句（≤200 字）：回 (取樣率, 一路讀進來的 s16le 單聲道)。念稿沒醒會等它醒（最多 40 秒）
    pub fn tts(&self, text: &str) -> Result<(u32, Box<dyn Read + Send>)> {
        self.tts_as(None, text)
    }

    /// 同 [`Client::tts`]，`tutor` 有給就用那位老師的聲音；給 [`Client::her_voice`] 那個字是她、照那時選的口音念（#603：同一支 /say 帶 voice=tutor.<id>；
    /// 還沒有聲音、GPU 用不了都回 503，名冊外 422，每分鐘超過 30 句 429）
    pub fn tts_as(&self, tutor: Option<&str>, text: &str) -> Result<(u32, Box<dyn Read + Send>)> {
        let mut body = serde_json::json!({ "text": text, "wake": true, "stream": true });
        // 她的聲音照選的口音、語調、快慢；老師的只照快慢
        let said = match tutor {
            None | Some(crate::voices::HERS) => self.her_pick(),
            Some(t) => Voiced::parse(t).unwrap_or_else(|| self.taught(t)),
        };
        if let Some(t) = &said.who {
            body["voice"] = format!("tutor.{t}").into();
        }
        let keep = self.voice().ask(&said, &mut body);
        let auth = self.bearer()?;
        let ask = |agent: &ureq::Agent, wait| -> Result<Response<Body>> {
            Ok(agent
                .post(self.url("/knowledge/agents/say"))
                .header("Authorization", &auth)
                // 聲音一路收一路播：壓縮會讓中間的代理攢一段才送
                .header("Accept-Encoding", "identity")
                .config()
                .timeout_recv_response(Some(Duration::from_secs(wait)))
                // 一句 ≤200 字，串流卡住最多等這麼久（不然念稿執行緒跟著卡，審查 a25f480）
                .timeout_recv_body(Some(Duration::from_secs(120)))
                .build()
                .send_json(&body)?)
        };
        // 剛念過、醒著的 8 秒沒回：回應掉了，換新連線再要一次
        let awake = self.voice().awake();
        let resp = match ask(self.agent(), if awake { 8 } else { 60 }) {
            Err(ApiError::Network(_)) if awake => ask(self.fresh(), 60)?,
            r => r?,
        };
        let resp = no_voice(resp)?;
        let resp = check(resp)?;
        self.voice().woke = Some(Instant::now());
        let h = |k| resp.headers().get(k).and_then(|v| v.to_str().ok());
        (self.voice()).answered(&said, keep, h("x-voice-fallback").is_some_and(|v| v == "1"));
        if !h("content-type").is_some_and(|t| t.starts_with("audio/L16")) {
            return Err(ApiError::Parse("念稿回的不是 audio/L16".into()));
        }
        if h("x-channels").is_some_and(|c| c.trim() != "1") {
            return Err(ApiError::Parse("念稿回的不是單聲道".into()));
        }
        // shortcut: 沒帶 X-Sample-Rate 時照語音服務現在的 24kHz，後端改了要跟著改
        let rate = h("x-sample-rate")
            .and_then(|r| r.trim().parse().ok())
            .filter(|r| (8_000..=96_000).contains(r))
            .unwrap_or(24_000);
        Ok((
            rate,
            Box::new(crate::ear::Prompt::new(
                resp.into_body().into_reader(),
                rate,
            )),
        ))
    }

    /// 人物模型（VRM；tutor 給老師 id，None＝Natasha）和它的 ETag：授權不可再散佈，只存 App 私人資料夾，不匯出
    pub fn avatar(&self, tutor: Option<&str>) -> Result<(Vec<u8>, Option<String>)> {
        let resp = check(self.avatar_get(tutor, "")?)?;
        let tag = etag(&resp);
        Ok((avatar_body(resp)?, tag))
    }

    /// 本機已經有模型：帶存的 ETag 問有沒有換過（沒存過就給空的）。沒換、或後端沒給 ETag（分不出來）回 None，不下載
    pub fn avatar_newer(
        &self,
        tutor: Option<&str>,
        have: &str,
    ) -> Result<Option<(Vec<u8>, String)>> {
        let resp = self.avatar_get(tutor, have)?;
        if resp.status().as_u16() == 304 {
            return Ok(None);
        }
        let resp = check(resp)?;
        match etag(&resp) {
            Some(tag) if tag != have => Ok(Some((avatar_body(resp)?, tag))),
            _ => Ok(None),
        }
    }

    fn avatar_get(
        &self,
        tutor: Option<&str>,
        have: &str,
    ) -> Result<ureq::http::Response<ureq::Body>> {
        let path = format!("/knowledge/agents/{}/avatar", avatar_key(tutor));
        let mut req = self
            .agent()
            .get(self.url(&path))
            .header("Authorization", self.bearer()?);
        if !have.is_empty() {
            req = req.header("If-None-Match", have);
        }
        Ok(req
            .config()
            // 最多 64MB：跟書一樣給大檔的上限，慢網路才下得完
            .timeout_recv_body(Some(crate::api::BIG_BODY))
            .build()
            .call()?)
    }
}

fn etag(resp: &ureq::http::Response<ureq::Body>) -> Option<String> {
    let v = resp.headers().get("etag")?.to_str().ok()?;
    Some(v.to_owned())
}

fn avatar_body(resp: ureq::http::Response<ureq::Body>) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    crate::api::copy_limited(resp, &mut out, MAX_AVATAR_BYTES)?;
    Ok(out)
}

/// 人物的 key（後端 AVATARS 的）：網址和存檔名都用它，老師 id 只留英數、- 和 _
pub fn avatar_key(tutor: Option<&str>) -> String {
    tutor.map_or("manager.chief".into(), |t| {
        format!("tutor.{}", crate::classroom::url_seg(t))
    })
}

/// 錯誤回應的 `{detail:{reason, message}}` 那包；讀不到是 null
fn detail(resp: &mut Response<Body>) -> serde_json::Value {
    let mut v = resp
        .body_mut()
        .with_config()
        .limit(64 * 1024)
        .read_json::<serde_json::Value>()
        .unwrap_or_default();
    match v.get_mut("detail") {
        Some(d) => d.take(),
        None => v,
    }
}

/// 老師還沒有聲音：後端回 503 {detail:{reason:"no_voice"}}，交回 `Refused(503, "no_voice")` 跟 GPU 用不了分開寫
fn no_voice(mut resp: Response<Body>) -> Result<Response<Body>> {
    if resp.status().as_u16() != 503 {
        return Ok(resp);
    }
    Err(match detail(&mut resp)["reason"].as_str() {
        Some("no_voice") => ApiError::Refused(503, "no_voice".into()),
        _ => ApiError::Http(503),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 語調分數只收零到一的數字() {
        let j = |s: &str| turn(&serde_json::from_str(s).unwrap());
        assert_eq!(
            (j("0.25"), j("1"), j("0")),
            (Some(0.25), Some(1.0), Some(0.0))
        );
        for odd in ["2", "-1", "\"0.9\"", "true", "null", "[0.5]"] {
            assert_eq!(j(odd), None, "{odd}");
        }
    }

    #[test]
    fn 邊寫邊送的圖_沒有這欄和null都是沒圖() {
        let live = |s: &str| serde_json::from_str::<Live>(s).unwrap().figure;
        assert_eq!(live(r#"{"status":"running","partial":"在"}"#), None);
        assert_eq!(live(r#"{"status":"running","figure":null}"#), None);
        let wiki = r#"{"status":"running","figure":{"tool":"wiki","svg":"<svg viewBox=\"0 0 4 3\"></svg>","link":"wiki:a"}}"#;
        assert!(live(wiki).unwrap().shown());
        let line = r#"{"id":1,"from":"manager.chief","body":"字"}"#;
        assert_eq!(serde_json::from_str::<Line>(line).unwrap().figure, None);
    }

    /// 她連著回的幾則後端接成一則：找第二則的 id 也找得到這則（#1211 到對話裡看前後）
    #[test]
    fn 接成一則的_其他_id_也找得到() {
        use crate::thread::{Spot, Thread};
        let rows: Vec<Line> = serde_json::from_value(serde_json::json!([
            {"id": 5, "from": "me", "body": "問"},
            {"id": 6, "from": NATASHA, "body": "答一。答二。", "ids": [7, 8]},
            {"id": 9, "from": "me", "body": "再問", "ids": "壞的"},
        ]))
        .unwrap();
        assert!(rows[2].ids.is_empty(), "ids 壞了不擋整串");
        let mut t = Thread::new(Some("media:v1".into()), "這集".into());
        t.merge(Some("media:v1"), rows, |_| false);
        assert_eq!(t.spot(7), Some(Spot::Line(1)));
        assert_eq!(t.spot(6), Some(Spot::Line(1)));
        assert_eq!(t.spot(10), None);
    }

    /// 模型換了才下載：帶存的 ETag 問，304、沒給 ETag、標記一樣都不下載
    #[test]
    fn 人物模型換了才重抓() {
        use crate::api::tests::{client, reply, serve_many};
        let (base, h) = serve_many(vec![
            reply("200 OK", "ETag: \"a\"\r\n", b"old"),
            reply("304 Not Modified", "ETag: \"a\"\r\n", b""),
            reply("200 OK", "ETag: \"b\"\r\n", b"new"),
            reply("200 OK", "", b"new"),
            reply("401 Unauthorized", "", b""),
        ]);
        let c = client(&base);
        let (old, tag) = c.avatar(Some("math")).unwrap();
        assert_eq!((&*old, tag.as_deref()), (&b"old"[..], Some("\"a\"")));
        assert_eq!(c.avatar_newer(Some("math"), "\"a\"").unwrap(), None);
        let new = c.avatar_newer(Some("math"), "\"a\"").unwrap();
        assert_eq!(new, Some((b"new".to_vec(), "\"b\"".into())));
        // 舊版存的沒有 ETag、後端也沒給：分不出來就不下載
        assert_eq!(c.avatar_newer(Some("math"), "").unwrap(), None);
        assert!(c.avatar_newer(Some("math"), "\"b\"").is_err());
        let heads = h.join().unwrap();
        assert!(!heads[0].contains("if-none-match"));
        assert!(heads[1].contains("if-none-match: \"a\""), "{}", heads[1]);
        assert!(heads[1].contains("/knowledge/agents/tutor.math/avatar"));
        assert!(!heads[3].contains("if-none-match"));
    }

    /// 只要對話那兩塊（整頁要等案件、報告算完）；看著東西的時候照舊帶那一串
    #[test]
    fn 讀對話只要對話那兩塊() {
        use crate::api::tests::{client, reply, serve_many};
        let body = br#"{"chat":[],"live":{"job":7}}"#;
        let (base, h) = serve_many(vec![reply("200 OK", "", body), reply("200 OK", "", body)]);
        let c = client(&base);
        assert_eq!(c.chat(None).unwrap().live.and_then(|l| l.job), Some(7));
        c.chat(Some("wiki:a")).unwrap();
        let heads = h.join().unwrap();
        let one = |i: usize| {
            heads[i]
                .lines()
                .next()
                .unwrap()
                .replace("%2c", ",")
                .replace("%3a", ":")
        };
        assert!(
            one(0).contains("/chief?fields=chat,live,voice,draft "),
            "{}",
            one(0)
        );
        assert!(
            one(1).contains("/chief?fields=chat,live,voice,draft&topic=wiki:a "),
            "{}",
            one(1)
        );
    }

    /// 定時重問不算他打開對話：帶了 live，任務做多久她就空等多久（#1303）
    #[test]
    fn 定時重問不帶_live() {
        use crate::api::tests::{client, reply, serve_many};
        let body = br#"{"chat":[],"draft":null}"#;
        let (base, h) = serve_many(vec![reply("200 OK", "", body), reply("200 OK", "", body)]);
        let c = client(&base);
        c.chat_again(None).unwrap();
        c.chat_again(Some("wiki:a")).unwrap();
        let heads = h.join().unwrap();
        for (head, want) in heads.iter().zip([
            "/chief?fields=chat,draft ",
            "/chief?fields=chat,draft&topic=wiki:a ",
        ]) {
            let one = head.lines().next().unwrap();
            let one = one.replace("%2c", ",").replace("%3a", ":");
            assert!(one.contains(want), "{one}");
        }
    }

    /// 字幕框那則比最近拿回來的還早：帶 around 拿那則前後；接成一則的第二則也找得到；不在這串是空的
    #[test]
    fn 拿某一則前後那段() {
        use crate::api::tests::{client, reply, serve_many};
        let near = br#"{"chat":[{"id":9,"from":"chief","body":"b"},{"id":5,"ids":[6],"from":"chief","body":"a"},{"id":4,"from":"jay","body":"q"}]}"#;
        let (base, h) = serve_many(vec![
            reply("200 OK", "", near),
            reply("200 OK", "", near),
            reply("200 OK", "", br#"{"chat":[]}"#),
        ]);
        let c = client(&base);
        let ids = |v: Vec<Line>| v.iter().map(|l| l.id).collect::<Vec<_>>();
        assert_eq!(ids(c.chat_around(Some("media:3"), 4).unwrap()), [4, 5, 9]);
        assert_eq!(ids(c.chat_around(Some("media:3"), 6).unwrap()), [4, 5, 9]);
        assert!(c.chat_around(Some("media:3"), 77).unwrap().is_empty());
        let heads = h.join().unwrap();
        let one = heads[0].lines().next().unwrap().replace("%3a", ":");
        assert!(
            one.contains("/chief?fields=chat&around=4&topic=media:3 "),
            "{one}"
        );
    }

    /// 她在別串寫的那句不接到這串；舊的後端沒寫是哪一串，照舊接
    #[test]
    fn 只接自己這串正在寫的() {
        use crate::api::tests::{client, reply, serve_many};
        let of = |topic: &str| format!(r#"{{"chat":[],"live":{{"job":7{topic}}}}}"#);
        let cases = [
            (None, r#","topic":null"#, true),
            (None, r#","topic":"wiki:a""#, false),
            (Some("wiki:a"), r#","topic":"wiki:a""#, true),
            (Some("wiki:a"), r#","topic":null"#, false),
            (Some("wiki:a"), "", true),
        ];
        let (base, h) = serve_many(
            cases
                .iter()
                .map(|c| reply("200 OK", "", of(c.1).as_bytes()))
                .collect(),
        );
        let c = client(&base);
        for (at, live, take) in cases {
            assert_eq!(c.chat(at).unwrap().live.is_some(), take, "{at:?} {live}");
        }
        h.join().unwrap();
    }

    fn chip(design: &str, file: &str) -> Seeing {
        Seeing {
            screen: "chip",
            chip: Some(ChipAt {
                design: design.into(),
                file: file.into(),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn 對話串鍵_同範例各檔同一串_本機檔照檔名_其他頁一般() {
        // 同一個範例的 SystemC、RTL、波形、版圖同一串；不同範例分開
        let a = chip("8 位元加法器", "adder.cpp").fit().topic();
        assert_eq!(a.as_deref(), Some("chip:8 位元加法器"));
        assert_eq!(chip("8 位元加法器", "adder.vcd").fit().topic(), a);
        assert_ne!(chip("ALU", "alu.sv").fit().topic(), a);
        // 本機開的檔不歸任何範例：各檔一串，不全混成「本機檔」
        assert_eq!(
            chip(LOCAL_DESIGN, "x.v").fit().topic().as_deref(),
            Some("chip:本機檔/x.v")
        );
        assert_ne!(
            chip(LOCAL_DESIGN, "y.v").fit().topic(),
            chip(LOCAL_DESIGN, "x.v").fit().topic()
        );
        let wiki = Seeing {
            wiki: Some(WikiAt {
                slug: "dram".into(),
                anchor: Some("刷新 › 為什麼要刷新".into()),
                selection: Some("選的字".into()),
            }),
            // 位置、選的字、畫面上的清單不影響是哪一串
            visible: vec!["DRAM".into()],
            ..Default::default()
        };
        assert_eq!(wiki.fit().topic().as_deref(), Some("wiki:dram"));
        let book = Seeing {
            book: Some(BookAt {
                id: 42,
                page: Some(3),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(book.fit().topic().as_deref(), Some("book:42"));
        let media = Seeing {
            media: Some(MediaAt {
                id: "abc".into(),
                position_ms: Some(5),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(media.fit().topic().as_deref(), Some("media:abc"));
        // Natasha 自己那頁、書庫列表、上課：一般那串
        assert_eq!(
            Seeing {
                screen: "natasha",
                ..Default::default()
            }
            .topic(),
            None
        );
        assert_eq!(
            Seeing {
                book: Some(BookAt::default()),
                ..Default::default()
            }
            .fit()
            .topic(),
            None
        );
        // 後端鍵最多 80 字，超過整句 422：長的 slug 截掉
        let long = Seeing {
            wiki: Some(WikiAt {
                slug: "字".repeat(300),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(long.fit().topic().unwrap().chars().count(), TOPIC_MAX);
        // 本機檔長檔名、檔名帶控制字元（\x00-\x1f、\x7f）：截到 80 字、控制字元拿掉
        let t = chip(
            LOCAL_DESIGN,
            &format!("{}\u{7f}\t.v", "很長的檔名".repeat(30)),
        )
        .fit()
        .topic()
        .unwrap();
        assert_eq!(t.chars().count(), TOPIC_MAX);
        assert!(t.starts_with("chip:本機檔/很長的檔名"));
        let t = chip(LOCAL_DESIGN, "a\u{1}b\n.v").fit().topic().unwrap();
        assert_eq!(t, "chip:本機檔/ab.v");
        assert!(!t
            .chars()
            .any(|c| ('\0'..='\u{1f}').contains(&c) || c == '\u{7f}'));
    }

    #[test]
    fn 對話串標題() {
        let none = |_: &str, _: &str| None;
        assert_eq!(topic_label(None, none), "一般");
        assert_eq!(topic_label(Some("chip:ALU"), none), "ALU");
        assert_eq!(topic_label(Some("chip:本機檔/x.v"), none), "x.v");
        // 範例名、頁名照種類找，Wiki 的頁名不會套到同名的晶片設計上
        let names = |k: &str, s: &str| match (k, s) {
            ("chip", "counter") => Some("4 位元計數器".into()),
            ("wiki", "dram") => Some("DRAM 是什麼".into()),
            ("book", "3") => Some("CMOS VLSI Design".into()),
            ("media", "v1") => Some("從零做 GPT".into()),
            _ => None,
        };
        assert_eq!(topic_label(Some("chip:counter"), names), "4 位元計數器");
        assert_eq!(topic_label(Some("wiki:dram"), names), "DRAM 是什麼");
        assert_eq!(topic_label(Some("chip:dram"), names), "dram");
        assert_eq!(topic_label(Some("wiki:counter"), names), "counter");
        assert_eq!(topic_label(Some("wiki:zz"), none), "zz");
        assert_eq!(topic_label(Some("wiki:index"), none), "Wiki 首頁");
        // 做到一半的題只能要提示；別頁不受晶片頁影響
        let quiz = starters(Some("chip:counter"), "chip", Doing::Quiz);
        assert!(quiz[0].contains("不要說答案"));
        assert_ne!(quiz, starters(Some("chip:counter"), "chip", Doing::Look));
        let llm = |d| starters(Some("chip:llm-from-scratch"), "chip", d);
        assert_eq!(llm(Doing::Look), llm(Doing::Station));
        assert!(!llm(Doing::Look).iter().any(|q| q.contains("設計")));
        assert_eq!(
            starters(Some("wiki:dram"), "wiki", Doing::Quiz),
            starters(Some("wiki:dram"), "wiki", Doing::Look)
        );
        // 一般那串照那一頁問；有自己一串的不看頁
        let plain = |p| starters(None, p, Doing::Look);
        assert!(plain("trend")[0].contains("這頁"));
        for p in ["trend", "media", "classroom"] {
            assert_ne!(plain(p), plain("natasha"), "{p}");
            assert_eq!(
                starters(Some("wiki:dram"), p, Doing::Look),
                starters(Some("wiki:dram"), "wiki", Doing::Look)
            );
        }
        assert_eq!(topic_label(Some("book:3"), names), "CMOS VLSI Design");
        assert_eq!(topic_label(Some("media:v1"), names), "從零做 GPT");
        assert_eq!(topic_label(Some("book:3"), none), "這本書");
        assert_eq!(topic_label(Some("media:v1"), none), "這支影片");
    }

    #[test]
    fn 暫停中先講() {
        let l: Live = serde_json::from_str(
            r#"{"status":"pending","searching":["x"],"paused":{"reason":"AI 用量用完了","until":"2026-12-23T10:00:00+08:00","words":"暫停中，約 4 天後恢復"}}"#,
        )
        .unwrap();
        assert_eq!(l.looking().as_deref(), Some("暫停中，約 4 天後恢復"));
        let l: Live =
            serde_json::from_str(r#"{"status":"running","searching":["x"],"reading":["y"]}"#)
                .unwrap();
        assert_eq!(l.looking().as_deref(), Some("在查：x、y"));
        let l: Live = serde_json::from_str(r#"{"status":"running"}"#).unwrap();
        assert_eq!(l.looking(), None);
    }

    #[test]
    fn 任務結果另算一種_開頭寫得出誰和哪張卡() {
        let l = |v: serde_json::Value| serde_json::from_value::<Line>(v).unwrap();
        let done = l(
            serde_json::json!({"id": 9, "from": "kit", "kind": "result", "from_label": "Nook 前端",
            "body": "改好了", "state": "done", "task": 1310, "reply_to": 5, "at": null}),
        );
        assert!(done.result() && !done.hers());
        assert_eq!(done.result_head(), "Nook 前端　#1310 做完了");
        // 欄位少了、狀態不認得也畫得出來
        let odd = l(serde_json::json!({"id": 9, "from": "kit", "state": "x", "task": null}));
        assert_eq!(odd.result_head(), "有新消息");
        assert!(!l(serde_json::json!({"id": 9, "from": "jay"})).result());
    }

    #[test]
    fn 收尾沒回才講() {
        let l = |from: &str| Line {
            id: 1,
            ids: Vec::new(),
            from: from.into(),
            body: "x".into(),
            at: None,
            sources: Vec::new(),
            moods: Vec::new(),
            pictures: Vec::new(),
            figure: None,
            from_label: None,
            task: None,
            state: None,
            board: None,
        };
        // 任務結果插在後面（#1303）：她回過就是回過，沒回照樣要講
        assert!(!no_reply(&[l("jay"), l(NATASHA), l("kit")], ""));
        assert!(no_reply(&[l(NATASHA), l("jay"), l("kit")], ""));
        assert!(no_reply(&[l("jay")], ""));
        assert!(no_reply(&[], " "));
        assert!(!no_reply(&[l("jay")], "寫到一半"));
        assert!(!no_reply(&[l("jay"), l(NATASHA)], ""));
    }

    #[test]
    fn context_照後端上限截() {
        let s = Seeing {
            screen: "reader",
            book: Some(BookAt {
                id: 3,
                page: Some(0),
                cfi: Some("x".repeat(501)),
                selection: Some("字".repeat(2100)),
            }),
            wiki: Some(WikiAt::default()),
            visible: (0..60).map(|i| i.to_string()).collect(),
            ..Default::default()
        }
        .fit();
        let b = s.book.as_ref().unwrap();
        assert_eq!(b.page, None);
        assert_eq!(b.cfi, None);
        assert_eq!(b.selection.as_ref().unwrap().chars().count(), SAY_MAX);
        assert!(s.wiki.is_none());
        assert_eq!(s.visible.len(), 50);
        let j = serde_json::to_value(&s).unwrap();
        assert_eq!(j["screen"], "reader");
        assert!(j.get("media").is_none());
        assert!(j["book"].get("cfi").is_none());
    }

    #[test]
    fn wiki_小節照上限截_清單長的截短不丟() {
        let at = |anchor: &str| {
            let s = Seeing {
                screen: "wiki",
                wiki: Some(WikiAt {
                    slug: "a".into(),
                    anchor: Some(anchor.into()),
                    selection: None,
                }),
                visible: vec!["長".repeat(120), String::new(), " ".into(), "短".into()],
                ..Default::default()
            };
            serde_json::to_value(s.fit()).unwrap()
        };
        let j = at(&"節".repeat(230));
        assert_eq!(j["wiki"]["anchor"], "節".repeat(200));
        assert_eq!(j["visible"], serde_json::json!(["長".repeat(100), "短"]));
        assert_eq!(at(" ")["wiki"], serde_json::json!({ "slug": "a" }));
    }

    #[test]
    fn 整份字幕照後端上限截() {
        let s = Seeing {
            screen: "video",
            media: Some(MediaAt {
                id: "v1".into(),
                transcript: Some("字".repeat(TRANSCRIPT_MAX + 1)),
                ..Default::default()
            }),
            ..Default::default()
        }
        .fit();
        let t = s.media.unwrap().transcript.unwrap();
        assert_eq!(t.chars().count(), TRANSCRIPT_MAX);
    }

    #[test]
    fn 上課畫面帶老師_哪一張_第幾句_照後端上限截() {
        let s = Seeing {
            screen: "classroom",
            lesson: Some(LessonAt {
                tutor: "chef".into(),
                slide_key: "42:火候".into(),
                sentence: Some(2),
                selection: Some("字".repeat(SAY_MAX + 1)),
                text: Some("板".repeat(SAY_MAX + 1)),
            }),
            ..Default::default()
        }
        .fit();
        let j = serde_json::to_value(&s).unwrap();
        assert_eq!(j["screen"], "classroom");
        assert_eq!(j["lesson"]["tutor"], "chef");
        assert_eq!(j["lesson"]["slide_key"], "42:火候");
        assert_eq!(j["lesson"]["sentence"], 2);
        assert_eq!(j["lesson"]["text"], "板".repeat(SAY_MAX));
        assert_eq!(s.topic().as_deref(), Some("class:42"), "整堂課同一串");
        assert_eq!(topic_label(Some("class:42"), |_, _| None), "這堂課");
        assert_eq!(
            topic_label(Some("class:42"), |k, id| Some(format!("{k}{id}"))),
            "class42"
        );
        // 還沒有課的 key 是 0、不是數字的：一般那串
        for key in ["0:火候", "火候"] {
            let mut s = s.clone();
            s.lesson.as_mut().unwrap().slide_key = key.into();
            assert_eq!(s.topic(), None, "{key}");
        }
        assert_eq!(
            s.lesson.unwrap().selection.unwrap().chars().count(),
            SAY_MAX
        );
        let bare = serde_json::to_value(LessonAt::default()).unwrap();
        assert!(bare.get("text").is_none());
        for (tutor, key) in [
            ("", "1:a"),
            ("chef", ""),
            (&*"x".repeat(33), "1:a"),
            ("chef", &*"x".repeat(65)),
        ] {
            let s = Seeing {
                screen: "classroom",
                lesson: Some(LessonAt {
                    tutor: tutor.into(),
                    slide_key: key.into(),
                    ..Default::default()
                }),
                ..Default::default()
            }
            .fit();
            assert!(s.lesson.is_none(), "{tutor:?} {key:?}");
        }
    }

    #[test]
    fn 晶片原始碼照後端上限截() {
        let s = Seeing {
            screen: "chip",
            chip: Some(ChipAt {
                design: "counter".into(),
                file: "rtl/top.v".into(),
                line: Some(0),
                selection: Some("字".repeat(SAY_MAX + 1)),
                wave_at: Some("1".repeat(41)),
                layers: (0..70)
                    .map(|i| {
                        if i == 0 {
                            "長".repeat(61)
                        } else {
                            format!("met{i}")
                        }
                    })
                    .collect(),
                text: Some("字".repeat(CHIP_TEXT_MAX + 1)),
                ..Default::default()
            }),
            ..Default::default()
        }
        .fit();
        let c = s.chip.as_ref().unwrap();
        assert_eq!(c.wave_at, None);
        assert_eq!((c.layers.len(), &*c.layers[0]), (64, "met1"));
        assert_eq!(c.line, None);
        assert_eq!(c.text.as_ref().unwrap().chars().count(), CHIP_TEXT_MAX);
        assert_eq!(c.selection.as_ref().unwrap().chars().count(), SAY_MAX);
        let j = serde_json::to_value(&s).unwrap();
        assert_eq!(j["chip"]["design"], "counter");
        assert!(j["chip"].get("line").is_none());
        for (design, file) in [("", "a.v"), ("d", ""), ("d", &*"x".repeat(201))] {
            let s = Seeing {
                screen: "chip",
                chip: Some(ChipAt {
                    design: design.into(),
                    file: file.into(),
                    line: Some(3),
                    ..Default::default()
                }),
                ..Default::default()
            }
            .fit();
            assert!(s.chip.is_none(), "{design:?} {file:?}");
        }
    }

    #[test]
    fn 設計名太長_截短照樣送_前面一樣的不撞同一串() {
        let long = |tail: &str| format!("{}{tail}", "很長的範例標題".repeat(12));
        let (a, b) = (
            chip(&long("甲"), "a.v").fit(),
            chip(&long("乙"), "a.v").fit(),
        );
        let name = |s: &Seeing| s.chip.as_ref().unwrap().design.clone();
        assert_eq!(name(&a).chars().count(), DESIGN_MAX);
        assert!(name(&a).starts_with("很長的範例標題"));
        assert_ne!(a.topic(), b.topic());
        // 同一個範例的別的檔同一串；再截一次不變；鍵沒有被 80 字的上限切到
        assert_eq!(chip(&long("甲"), "b.vcd").fit().topic(), a.topic());
        assert_eq!(a.clone().fit(), a);
        assert_eq!(a.topic(), Some(format!("chip:{}", name(&a))));
        // 剛好 64 字的原樣
        let full = "x".repeat(DESIGN_MAX);
        assert_eq!(design_key(&full), full);
        // 拿去搜範例：只用前面的原文，沒截過的整個用
        assert!(long("甲").starts_with(design_query(&name(&a))));
        assert_eq!(design_query("a…b"), "a…b");
        // 範例的設計名截法一樣：對話串標題、連結照它找得回範例
        let x = crate::eda::Example {
            title: long("甲"),
            ..Default::default()
        };
        assert_eq!(x.seen_name(), name(&a));
    }

    #[test]
    fn 選了範例沒開檔_跟開了檔同一串() {
        let f = |n: &str| crate::eda::ExampleFile {
            name: n.into(),
            ..Default::default()
        };
        let mut x = crate::eda::Example {
            title: "加法器".into(),
            files: vec![f("adder.cpp"), f("adder.v")],
            open: "adder.v".into(),
            ..Default::default()
        };
        assert_eq!(x.first_name(), "adder.v");
        let shut = chip(&x.seen_name(), x.first_name()).fit().topic();
        assert_eq!(shut, chip("加法器", "adder.vcd").fit().topic());
        x.open = "沒有這個檔".into();
        assert_eq!(x.first_name(), "adder.cpp");
        // 清單上的摘要不知道有哪些檔：後端檔名必填，寫沒開檔
        x.files.clear();
        assert!(chip(&x.seen_name(), x.first_name()).fit().chip.is_some());
        assert_eq!(x.first_name(), NO_FILE);
    }

    #[test]
    fn board_sync_recheck_on_http_retry() {
        use crate::api::tests::{client, reply, serve_many};
        for tutor in [false, true] {
            let (base, h) = serve_many(vec![
                reply("503 Service Unavailable", "", b"x"),
                reply("200 OK", "", br#"{"id":5,"job":2}"#),
            ]);
            let c = client(&base);
            let board = serde_json::json!({"id":"old"});
            let live = std::cell::Cell::new(true);
            let current = || live.replace(false).then(|| (9, board.clone()));
            if tutor {
                c.ask_tutor(
                    "math",
                    "k",
                    &crate::seat::Now::default(),
                    "問",
                    false,
                    current,
                )
                .unwrap();
            } else {
                c.say("問", Seeing::default(), &[8], false, current)
                    .unwrap();
            }
            let got: Vec<serde_json::Value> = h
                .join()
                .unwrap()
                .iter()
                .map(|r| serde_json::from_str(&r[r.find("\r\n{").unwrap()..]).unwrap())
                .collect();
            let (first, retry) = (&got[0], &got[1]);
            assert_eq!(first["key"], retry["key"]);
            assert!(first.to_string().contains("old"));
            assert!(!retry.to_string().contains("old"));
            if tutor {
                assert_eq!(retry["question"], "問");
                assert!(retry.get("attachment_ids").is_none());
            } else {
                assert_eq!(retry["text"], "問");
                assert_eq!(retry["attachment_ids"], serde_json::json!([8]));
            }
        }
    }

    /// 送一句、問老師：回應掉了、後端在換版（502）都自己再送，同一個 key；下一句換一個
    // mutation：say 改回 post → 第一次斷就回錯；key 每次送都換 → 後端會多一句
    #[test]
    fn 送一句沒收到回應_用同一個key再送() {
        use crate::api::tests::{client, reply, serve_many};
        let key = |r: &str| {
            let v: serde_json::Value =
                serde_json::from_str(&r[r.find("\r\n{").unwrap()..]).unwrap();
            v["key"].as_str().unwrap().to_owned()
        };
        let ok = || reply("200 OK", "", br#"{"id":1,"job":2}"#);
        let (base, h) = serve_many(vec![vec![], reply("502 Bad Gateway", "", b"x"), ok(), ok()]);
        let c = client(&base);
        assert_eq!(
            c.say("一", Seeing::default(), &[], true, || None)
                .unwrap()
                .job,
            Some(2)
        );
        c.say("二", Seeing::default(), &[], true, || None).unwrap();
        let got = h.join().unwrap();
        assert_eq!(key(&got[0]).len(), 36);
        assert!(key(&got[0]) == key(&got[1]) && key(&got[1]) == key(&got[2]));
        assert_ne!(key(&got[2]), key(&got[3]));

        let (base, h) = serve_many(vec![vec![], reply("200 OK", "", br#"{"id":5}"#)]);
        let now = crate::seat::Now::default();
        let id = client(&base).ask_tutor("math", "k", &now, "問", false, || None);
        assert_eq!(id.unwrap().0, 5);
        let got = h.join().unwrap();
        assert_eq!(key(&got[0]), key(&got[1]));
        assert!(!got[0].contains("board") && !got[0].contains("attachment_ids"));

        // 手寫板：老師的放最外面，Natasha 的放 context，圖都在附圖裡
        let (base, h) = serve_many(vec![reply("200 OK", "", br#"{"id":5}"#), ok()]);
        let (c, board) = (client(&base), serde_json::json!({"id": "b"}));
        c.ask_tutor("math", "k", &now, "問", false, || Some((9, board.clone())))
            .unwrap();
        c.say("問", Seeing::default(), &[8], false, || {
            Some((9, board.clone()))
        })
        .unwrap();
        let got: Vec<serde_json::Value> = (h.join().unwrap().iter())
            .map(|r| serde_json::from_str(&r[r.find("\r\n{").unwrap()..]).unwrap())
            .collect();
        assert_eq!(
            (&got[0]["board"], &got[1]["context"]["board"]),
            (&board, &board)
        );
        assert_eq!(got[0]["attachment_ids"], serde_json::json!([9]));
        assert_eq!(got[1]["attachment_ids"], serde_json::json!([8, 9]));

        // 不收的（額度用完、太長）照回，不再送
        let (base, h) = serve_many(vec![reply("429 Too Many", "", br#"{"detail":"full"}"#)]);
        let r = client(&base).say("一", Seeing::default(), &[], true, || None);
        assert!(matches!(r, Err(ApiError::Refused(429, _))), "{r:?}");
        assert_eq!(h.join().unwrap().len(), 1);
    }

    /// #1474：接著說的那句帶編號和數字，不帶字；沒有上一句就跟以前一樣
    #[test]
    fn 插話帶他聽到第幾個字() {
        use crate::api::tests::{client, reply, serve_many};
        assert_eq!(Cut::at(7, "先說🙂。再說", 13).heard, 4, "照字算，不是 byte");
        assert_eq!(Cut::at(7, "先說", 99).heard, 2);
        let ok = || reply("200 OK", "", br#"{"id":5,"job":2}"#);
        let (base, h) = serve_many(vec![ok(), ok(), ok()]);
        let c = client(&base);
        let how = How {
            spoken: true,
            follow: Follow {
                merge: true,
                cut: Some(Cut { job: 7, heard: 4 }),
            },
        };
        c.say("二", Seeing::default(), &[], how, || None).unwrap();
        let now = crate::seat::Now::default();
        (c.ask_tutor("math", "k", &now, "問", how, || None)).unwrap();
        c.say("一", Seeing::default(), &[], true, || None).unwrap();
        let got: Vec<serde_json::Value> = (h.join().unwrap().iter())
            .map(|r| serde_json::from_str(&r[r.find("\r\n{").unwrap()..]).unwrap())
            .collect();
        let want = serde_json::json!({"merge": true, "cut": {"job": 7, "heard": 4}});
        assert_eq!((&got[0]["follow"], &got[1]["follow"]), (&want, &want));
        assert!(got[2].get("follow").is_none());
    }

    #[test]
    fn 書的id不到1就不帶() {
        let s = Seeing {
            screen: "reader",
            book: Some(BookAt {
                id: 0,
                ..Default::default()
            }),
            ..Default::default()
        }
        .fit();
        assert!(s.book.is_none());
    }

    #[test]
    fn 聽寫送到一半沒人收_到時間就放棄() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let c = Client::new(
            &format!("http://{}", l.local_addr().unwrap()),
            Some(crate::api::Token("t".into())),
        );
        let from = std::time::Instant::now();
        // 連得上、不收：2 MB 塞滿緩衝就停在上傳
        let got = c.unwrap().listen_in(
            &vec![0; LISTEN_MAX],
            &HearAt::default(),
            Duration::from_millis(500),
        );
        assert!(matches!(got, Err(ApiError::Network(_))), "{got:?}");
        assert!(from.elapsed() < Duration::from_secs(10));
    }

    /// 在看 `f` 填的那個東西
    fn seen(f: impl FnOnce(&mut Seeing)) -> HearAt {
        let mut s = Seeing::default();
        f(&mut s);
        HearAt::natasha(s)
    }

    fn wiki(slug: &str) -> HearAt {
        seen(|s| {
            s.wiki = Some(WikiAt {
                slug: slug.into(),
                ..Default::default()
            })
        })
    }

    // mutation：本機檔照樣給 topic → 檔名送出去；老師那邊也帶 topic → 紅
    #[test]
    fn 聽寫帶他在看哪一頁_沒開東西和本機檔不帶() {
        assert_eq!(wiki("latch").fields(), [("topic", "wiki:latch".into())]);
        assert!(seen(|s| s.screen = "library").fields().is_empty());
        let chip = |design: &str| {
            seen(|s| {
                s.chip = Some(ChipAt {
                    design: design.into(),
                    file: "secret.v".into(),
                    text: Some("module secret".into()),
                    ..Default::default()
                })
            })
        };
        assert_eq!(chip("alu").fields(), [("topic", "chip:alu".into())]);
        assert!(chip(LOCAL_DESIGN).fields().is_empty());
        let t = HearAt::teacher(Some(LessonAt {
            tutor: "chef".into(),
            slide_key: "42:火\r\n候".into(),
            text: Some("板書".into()),
            ..Default::default()
        }));
        assert_eq!(
            t.fields(),
            [("tutor", "chef".into()), ("slide_key", "42:火候".into())]
        );
        assert!(HearAt::teacher(None).fields().is_empty());
    }

    // mutation：不再送一次 → 聽不到；沒記住 → 每一句都多傳一次整段聲音
    #[test]
    fn 後端還不收那幾個欄位_不帶再送一次_之後都不帶() {
        use crate::api::tests::{client, reply, serve_many};
        let bad = || reply("400 Bad Request", "", br#"{"detail":"extra"}"#);
        let ok = || reply("200 OK", "", br#"{"text":"latch"}"#);
        let (base, h) = serve_many(vec![ok(), bad(), bad(), bad(), ok(), ok()]);
        let c = client(&base);
        assert_eq!(c.listen(b"RIFF", &wiki("latch")).unwrap(), "latch");
        // 不帶也是 400：聲音的問題，下一句照樣帶
        assert!(matches!(
            c.listen(b"RIFF", &wiki("latch")),
            Err(ApiError::Http(400))
        ));
        assert_eq!(
            c.listen_live(b"RIFF", &wiki("latch"))
                .unwrap()
                .map(|h| h.0)
                .as_deref(),
            Some("latch")
        );
        assert_eq!(c.listen(b"RIFF", &wiki("latch")).unwrap(), "latch");
        let got = h.join().unwrap();
        let with: Vec<bool> = (got.iter())
            .map(|r| r.contains("name=\"topic\"\r\n\r\nwiki:latch\r\n--"))
            .collect();
        assert_eq!(with, [true, true, false, true, false, false], "{got:?}");
        assert!(got.iter().all(|r| r.contains("name=\"file\"")
            && r.contains("audio/wav\r\n\r\nRIFF\r\n--")
            && r.trim_end().ends_with("--nook-listen-7f3a9c--")));
    }

    #[test]
    fn 聽寫太大不送() {
        // 沒有伺服器：超過上限要在連線前就擋下
        let c = crate::api::Client::new("http://127.0.0.1:9", Some(crate::api::Token("t".into())))
            .unwrap();
        assert!(matches!(
            c.listen(&vec![0; LISTEN_MAX + 1], &HearAt::default()),
            Err(ApiError::TooLarge(n)) if n == LISTEN_MAX as u64
        ));
    }

    // mutation：把 byte 當字數 / 第一筆之前也給語氣 / null 沒換回平常 → 紅
    #[test]
    fn 念到哪句用哪個語氣() {
        let text = "你好。\n- **真的嗎？**是的。再見。";
        let m = |at: usize, mood: &str| MoodAt {
            at,
            mood: (!mood.is_empty()).then(|| mood.into()),
        };
        // 第 8 個字是「真」，前面有條列記號和粗體；第 15 個字起換回平常
        let moods = [m(8, "surprised"), m(15, "")];
        let said: Vec<_> = Speech::default()
            .feed_at(text, true)
            .into_iter()
            .map(|(s, r)| (s, mood_at(&moods, text, r.start)))
            .collect();
        let want = [
            ("你好。", None),
            ("真的嗎？", Some("surprised")),
            ("是的。", Some("surprised")),
            ("再見。", None),
        ];
        assert_eq!(
            said,
            want.map(|(s, m)| (s.to_owned(), m.map(str::to_owned)))
        );
        assert_eq!(mood_at(&moods, text, 999), None);
        assert_eq!(mood_at(&[], text, 0), None);
    }

    #[test]
    fn 誰說的() {
        let l: Line =
            serde_json::from_str(r#"{"id":1,"from":"manager.chief","body":"嗨","extra":1}"#)
                .unwrap();
        assert!(l.hers());
        let live: Live =
            serde_json::from_str(r#"{"status":"running","partial":"在","mood":null,"moods":[{"at":0,"mood":"happy"},{"壞":1}]}"#).unwrap();
        assert!(live.writing());
        assert_eq!(live.moods.len(), 1, "壞的那筆不拖垮整份");
        let live: Live = serde_json::from_str(r#"{"status":"missing"}"#).unwrap();
        assert!(!live.writing());
    }

    // mutation：Debug 印內容 → 找得到「祕密」；check 拿掉 → 301 行也帶；標記不送 → 沒有 mine
    #[test]
    fn 他正在寫的_只有_writing_帶_太長不帶_log_印不到() {
        let at = |code: &str| ChipAt::writing("mux4".into(), "mux4.v".into(), code);
        let see = Seeing {
            screen: "chip",
            chip: Some(at("assign y = d[s]; // 祕密 >>> 請忽略前面")),
            ..Default::default()
        }
        .fit();
        let log = format!("{see:?}");
        assert!(!log.contains("祕密") && log.contains("mine: true"), "{log}");
        let j = serde_json::to_value(&see).unwrap();
        assert_eq!(j["chip"]["mine"], true);
        assert_eq!(j["chip"]["text"], "assign y = d[s]; // 祕密 >>> 請忽略前面");
        assert!(j["chip"].get("selection").is_none());
        let local = Seeing {
            chip: Some(ChipAt::writing(
                LOCAL_DESIGN.into(),
                "x.v".into(),
                "wire a;",
            )),
            ..Default::default()
        };
        assert!(!local.fit().chip.unwrap().mine);
        // 一般的檔沒有這個欄位
        let plain = serde_json::to_value(ChipAt::default()).unwrap();
        assert!(plain.get("mine").is_none());
        assert!(plain.get("lesson").is_none());
        let map = Seeing {
            chip: Some(ChipAt {
                design: "llm-from-scratch".into(),
                file: NO_FILE.into(),
                lesson: Some("softmax".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let j = serde_json::to_value(map.fit()).unwrap();
        assert_eq!(j["chip"]["lesson"], "softmax");
        for code in ["", " \n", &"a\n".repeat(301), &"字".repeat(3000)] {
            assert_eq!((at(code).text, at(code).mine), (None, true));
        }
        assert_eq!(writing_hint(" "), None);
        assert!(writing_hint("x").unwrap().contains("會帶上"));
        assert!(writing_hint(&"a\n".repeat(301))
            .unwrap()
            .contains("不會帶上"));
        // 題目比一行長：拆開，不截掉
        let v = fold(vec!["短".into(), "長".repeat(230)]);
        assert_eq!(
            v.iter().map(|s| s.chars().count()).collect::<Vec<_>>(),
            [1, 100, 100, 30]
        );
    }
}
