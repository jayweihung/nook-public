//! 我的單字庫（#1276）：影音字幕、聽力教材、字表的字存起來，連那句話和那句的聲音，之後每天複習幾張。
//! 排程在後端（跟 Wiki 每日複習同一套），這裡是資料、斷網也不會丟的佇列（[`store::Words`]）、斷字（[`text`]）。
//! 桌面和 Android 共用。

use std::collections::HashSet;

use serde::{Deserialize, Deserializer, Serialize};

use crate::api::{check_detail, ApiError, Client, Result};
use crate::media::Illustration;
use crate::quiz::VocabWord;
use crate::wiki_read::Grade;

pub mod say;
pub mod store;
pub mod text;

pub use store::{Session, Stored, Synced, View, Words};
use text::{clip, key, Pick};

const WORDS: &str = "/knowledge/words";
const MINE: &str = "/knowledge/words/mine";
const REVIEW: &str = "/knowledge/wiki/review";
/// 原句的聲音最長幾毫秒（後端同樣的上限）
const MAX_CLIP_MS: i64 = 20_000;
/// 單字歌整首放：後端給 10 到 75 秒的，壞掉的檔也不會一直放
const MAX_SONG_MS: i64 = 180_000;
/// 他自己寫的意思最多幾個字
pub const MAX_ZH: usize = 200;
/// 忘了這麼多次，翻面後提醒換個意思、加一句，或不再出
pub const MANY_LAPSES: u32 = 8;

/// 後端沒有的欄位給 `null`：跟沒給一樣當空的
fn nul<'de, D, T>(d: D) -> std::result::Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// 一個意思
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sense {
    #[serde(deserialize_with = "nul")]
    pub id: String,
    #[serde(deserialize_with = "nul")]
    pub pos: String,
    #[serde(deserialize_with = "nul")]
    pub zh: Vec<String>,
    pub en: Option<String>,
    /// 哪個專業領域（「電腦」「醫學」）；一般的意思、舊的後端沒有。畫面用 [`Sense::tag`]
    pub field: Option<String>,
    /// lesson（這集教材）、editor（編纂補的）、dict（字典）、user（他自己寫的）
    #[serde(deserialize_with = "nul")]
    pub from: String,
    /// 字典，可能不準（片語）
    #[serde(deserialize_with = "nul")]
    pub weak: bool,
}

impl Sense {
    /// 沒有中文就用英文解釋。專業領域的標記（「[計] 」）在 [`Sense::tag`]
    pub fn say(&self) -> String {
        match self.zh.is_empty() {
            true => self.en.clone().unwrap_or_default(),
            false => plain(&self.zh.join("、")),
        }
    }

    /// 意思前面的小標：哪個專業領域。後端有說就照它，沒有才看意思裡的「[計] 」；一般的意思是 None
    pub fn tag(&self) -> Option<&str> {
        let said = self.field.as_deref().map(str::trim);
        let f = (said.filter(|f| !f.is_empty())).or_else(|| Some(field_at(self.zh.first()?)?.0))?;
        Some(match f {
            "計" => "電腦",
            "醫" => "醫學",
            "化" => "化學",
            "經" => "經濟",
            "法" => "法律",
            "電" => "電子",
            "機" => "機械",
            "建" => "建築",
            "數" => "數學",
            f => f,
        })
    }

    /// 「形容詞 · 字典」；專業領域的是「字典」，領域在 [`Sense::tag`]
    pub fn label(&self) -> String {
        let pos = pos_zh(&self.pos);
        let from = match self.from.as_str() {
            "dict" if self.weak && self.tag().is_none() => "字典，可能不準",
            "dict" => "字典",
            "lesson" => "這集的教材",
            "editor" => "編纂補的",
            "user" => "我寫的",
            f => f,
        };
        match pos.is_empty() {
            true => from.into(),
            false => format!("{pos} · {from}"),
        }
    }
}

/// 開頭是「[計] 」這種標記：（計, 後面的）。只認方括號裡一到四個中文字
fn field_at(s: &str) -> Option<(&str, &str)> {
    let (f, rest) = s.trim_start().strip_prefix('[')?.split_once(']')?;
    let ok = (1..=4).contains(&f.chars().count()) && f.chars().all(|c| c >= '\u{4e00}');
    ok.then(|| (f, rest.trim_start()))
}

/// 意思拿掉「[計] 」這種標記：卡片正面、清單只放意思
fn plain(zh: &str) -> String {
    let (mut out, mut rest) = (String::with_capacity(zh.len()), zh);
    while let Some(at) = rest.find('[') {
        out.push_str(&rest[..at]);
        rest = match field_at(&rest[at..]) {
            Some((_, after)) => after,
            None => {
                out.push('[');
                &rest[at + 1..]
            }
        };
    }
    out + rest
}

fn nul_plain<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    Ok(plain(&nul::<_, String>(d)?))
}

pub(crate) fn opt_plain<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(d)?.map(|z| plain(&z)))
}

/// 意思：可能不準的排後面，其他照後端的順序。後端說得出領域的已經照這集排好（講電腦的那集，電腦的意思在前面），不動
fn nul_senses<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<Sense>, D::Error> {
    let mut v: Vec<Sense> = nul(d)?;
    v.sort_by_key(|s| s.weak && s.field.as_deref().is_none_or(|f| f.trim().is_empty()));
    Ok(v)
}

/// 詞性給人看的名字；字典用縮寫，字表用全名
pub fn pos_zh(pos: &str) -> &str {
    match pos.trim_end_matches('.') {
        "adj" | "a" => "形容詞",
        "adv" => "副詞",
        "n" => "名詞",
        "v" | "vt" | "vi" => "動詞",
        "prep" => "介系詞",
        "conj" => "連接詞",
        "pron" => "代名詞",
        "phrase" => "片語",
        p => crate::quiz::pos_name(p),
    }
}

/// 查字時順便說：已經在單字庫了
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mine {
    pub id: i64,
    #[serde(deserialize_with = "nul")]
    pub state: String,
    pub due: Option<String>,
    /// 這一句存過了
    #[serde(deserialize_with = "nul")]
    pub has_line: bool,
}

/// 查到的一個字（第一筆是建議存的，後面是別的可能）
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lookup {
    pub word: String,
    #[serde(deserialize_with = "nul")]
    pub part_of_speech: String,
    #[serde(deserialize_with = "nul")]
    pub cefr_level: String,
    pub ipa: Option<String>,
    #[serde(deserialize_with = "nul_senses")]
    pub senses: Vec<Sense>,
    #[serde(deserialize_with = "nul")]
    pub forms: Vec<String>,
    /// 在那句裡的位置（字元數）
    pub range: Option<(usize, usize)>,
    pub mine: Option<Mine>,
    /// 後端配的例句、圖、還在做的（同 [`Item`]；存過的字才有在做的）
    #[serde(deserialize_with = "crate::api::lenient")]
    pub examples: Vec<Example>,
    #[serde(deserialize_with = "art")]
    pub illustration: Option<Illustration>,
    #[serde(deserialize_with = "sung")]
    pub song: Option<Song>,
    #[serde(deserialize_with = "crate::api::lenient")]
    pub making: Vec<String>,
}

impl Lookup {
    /// 斷網、還沒查到時：意思先用我的單字、再用這台存的字表（大小寫不管、要整個一樣），都沒有就只有字
    pub fn here(text: &str, mine: &[Item], dict: &[VocabWord]) -> Lookup {
        let k = key(text);
        let own = |i: &&Item| key(&i.word) == k || i.forms.iter().any(|f| key(f) == k);
        if let Some(i) = mine.iter().find(own) {
            return Lookup {
                word: i.word.clone(),
                part_of_speech: i.pos.clone(),
                cefr_level: i.cefr_level.clone(),
                ipa: i.ipa.clone(),
                senses: i.senses.clone(),
                forms: i.forms.clone(),
                range: None,
                mine: Some(Mine {
                    id: i.id,
                    state: i.state.clone(),
                    due: i.due.clone(),
                    has_line: false,
                }),
                ..Lookup::default()
            };
        }
        let hits: Vec<&VocabWord> = (dict.iter())
            .filter(|w| w.word.eq_ignore_ascii_case(&k))
            .collect();
        let Some(w) = hits.first() else {
            return Lookup {
                word: k,
                ..Lookup::default()
            };
        };
        let senses = (hits.iter())
            .filter_map(|w| Some((w, w.zh.as_deref().filter(|z| !z.is_empty())?)))
            // 意思的編號是後端字典的，這裡不知道：點了也不送
            .map(|(w, zh)| Sense {
                pos: w.part_of_speech.clone(),
                zh: vec![zh.to_owned()],
                from: "dict".into(),
                ..Sense::default()
            });
        Lookup {
            word: w.word.clone(),
            part_of_speech: w.part_of_speech.clone(),
            cefr_level: w.cefr_level.clone(),
            ipa: hits.iter().find_map(|w| w.ipa.clone()),
            senses: senses.collect(),
            forms: vec![k],
            ..Lookup::default()
        }
    }
}

/// 卡片裡的一句
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Line {
    #[serde(deserialize_with = "nul")]
    pub id: i64,
    #[serde(deserialize_with = "nul")]
    pub kind: String,
    pub video_id: Option<String>,
    pub title: Option<String>,
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
    #[serde(deserialize_with = "nul")]
    pub text: String,
    pub zh: Option<String>,
    pub range: Option<(usize, usize)>,
    pub audio_url: Option<String>,
}

impl Line {
    /// 那個字在這句的位元組範圍
    pub fn at(&self) -> Option<std::ops::Range<usize>> {
        text::bytes(&self.text, self.range?)
    }

    /// 能放的那幾秒：網址、從哪、到哪
    pub fn clip(&self) -> Option<(&str, i64, i64)> {
        let url = self.audio_url.as_deref().filter(|u| !u.is_empty())?;
        let (a, b) = (self.start_ms?, self.end_ms?);
        let max = if self.kind == SONG {
            MAX_SONG_MS
        } else {
            MAX_CLIP_MS
        };
        (a >= 0 && b > a).then_some((url, a, b.min(a + max)))
    }

    /// 播放鈕上的字
    pub fn play_label(&self) -> &'static str {
        match self.kind == SONG {
            true => "聽歌",
            false => "聽原句",
        }
    }

    /// 「TED Talks Daily · 2:14」
    pub fn place(&self) -> Option<String> {
        let t = self.title.as_deref().filter(|t| !t.is_empty())?;
        Some(match self.start_ms {
            Some(ms) => format!("{t} · {}", crate::media::clock(ms)),
            None => t.into(),
        })
    }

    /// 句子底下那行，從哪裡來的：「影音庫 · TED · 2:14」「編輯寫的」；他自己存的只有哪一集
    pub fn source(&self) -> Option<String> {
        let by = match self.kind.as_str() {
            "video" => Some("影音庫"),
            "editor" => Some("編輯寫的"),
            NATASHA => Some("Natasha 說的"),
            NOTE => Some("單字庫的例句"),
            _ => None,
        };
        let all: Vec<String> = (by.map(String::from).into_iter())
            .chain(self.place())
            .collect();
        (!all.is_empty()).then(|| all.join(" · "))
    }
}

/// 後端配的例句：影音裡找到的（有那集、那幾秒）或編纂寫的（只有句子和中譯）
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Example {
    #[serde(deserialize_with = "nul")]
    pub en: String,
    pub zh: Option<String>,
    /// video、editor
    #[serde(deserialize_with = "nul")]
    pub from: String,
    /// 那個字在句子裡的位置（字元數）
    #[serde(deserialize_with = "crate::api::lenient_one")]
    pub range: Option<(usize, usize)>,
    pub video_id: Option<String>,
    pub title: Option<String>,
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
    pub audio_url: Option<String>,
}

impl Example {
    /// 跟存下來的那句一樣畫、一樣聽
    fn line(&self) -> Line {
        Line {
            id: 0,
            kind: self.from.clone(),
            video_id: self.video_id.clone(),
            title: self.title.clone(),
            start_ms: self.start_ms,
            end_ms: self.end_ms,
            text: self.en.clone(),
            zh: self.zh.clone().filter(|z| !z.trim().is_empty()),
            range: self.range,
            audio_url: self.audio_url.clone(),
        }
    }
}

/// [`Line::kind`]：Natasha 回答裡的一句
pub const NATASHA: &str = "natasha";
/// [`Line::kind`]：單字庫裡編輯寫的說明、例句
pub const NOTE: &str = "note";
/// [`Line::kind`]：整首歌
const SONG: &str = "song";

/// 單字歌（#1127）：幾個字一起寫的一首，AI 唱的
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Song {
    #[serde(deserialize_with = "nul")]
    pub url: String,
    /// 這首用到的字
    #[serde(deserialize_with = "crate::api::lenient")]
    pub words: Vec<String>,
    #[serde(deserialize_with = "crate::api::lenient")]
    pub lines: Vec<Lyric>,
    #[serde(deserialize_with = "crate::api::lenient_one")]
    pub credit: Option<Credit>,
}

/// 歌詞一句
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lyric {
    #[serde(deserialize_with = "nul")]
    pub en: String,
    pub zh: Option<String>,
}

/// 用哪個工具做的。授權要求播歌的地方一直看得到、點得到，沒有就整首不放
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Credit {
    pub text: String,
    pub url: String,
}

/// 設定頁也要列的那一個（授權條件）
pub const SONG_BY: (&str, &str) = ("ACE Music", "https://acemusic.ai");

impl Song {
    /// 跟原句用同一個播放：整首，字換成網址（畫面照它認是哪一首）
    pub fn line(&self) -> Line {
        Line {
            kind: SONG.into(),
            text: self.url.clone(),
            start_ms: Some(0),
            end_ms: Some(MAX_SONG_MS),
            audio_url: Some(self.url.clone()),
            ..Line::default()
        }
    }

    /// 「AI 唱的，用到 thrive、brisk」
    pub fn about(&self) -> String {
        match self.words.is_empty() {
            true => "AI 唱的".into(),
            false => format!("AI 唱的，用到 {}", self.words.join("、")),
        }
    }
}

/// 讀不懂、不是我們網站的檔、沒寫用哪個工具做的，都當沒有歌
fn sung<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Option<Song>, D::Error> {
    let got: Option<Song> = crate::api::lenient_one(d)?;
    Ok(got.filter(|s| {
        let named = |c: &Credit| !c.text.trim().is_empty() && c.url.starts_with("https://");
        s.url.starts_with("/static/") && s.credit.as_ref().is_some_and(named)
    }))
}

/// 單字圖：讀不懂、不安全、沒有圖的都當沒有
fn art<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Option<Illustration>, D::Error> {
    let got: Option<Illustration> = crate::api::lenient_one(d)?;
    Ok(got.and_then(|mut i| {
        i.drop_unsafe();
        i.image = i.image.take().filter(|u| u.starts_with("/static/"));
        (i.svg.is_some() || i.image.is_some()).then_some(i)
    }))
}

/// 我的一張單字卡
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Item {
    /// 負的：剛存、後端還沒收到
    pub id: i64,
    #[serde(deserialize_with = "nul")]
    pub key: String,
    #[serde(deserialize_with = "nul")]
    pub word: String,
    pub ipa: Option<String>,
    #[serde(deserialize_with = "nul")]
    pub pos: String,
    #[serde(deserialize_with = "nul")]
    pub cefr_level: String,
    #[serde(deserialize_with = "nul_plain")]
    pub zh: String,
    #[serde(deserialize_with = "nul")]
    pub zh_from: String,
    /// 他點過或寫過意思
    #[serde(deserialize_with = "nul")]
    pub zh_picked: bool,
    #[serde(deserialize_with = "nul_senses")]
    pub senses: Vec<Sense>,
    #[serde(deserialize_with = "nul")]
    pub forms: Vec<String>,
    /// new、learning、known、retired
    #[serde(deserialize_with = "nul")]
    pub state: String,
    pub due: Option<String>,
    pub interval_days: Option<f64>,
    #[serde(deserialize_with = "nul")]
    pub lapses: u32,
    #[serde(deserialize_with = "nul")]
    pub saved_at: String,
    #[serde(deserialize_with = "nul")]
    pub lines: Vec<Line>,
    #[serde(deserialize_with = "crate::api::lenient")]
    pub examples: Vec<Example>,
    #[serde(deserialize_with = "art")]
    pub illustration: Option<Illustration>,
    #[serde(deserialize_with = "sung")]
    pub song: Option<Song>,
    /// 後端還在做的：examples、picture；做完是空的
    #[serde(deserialize_with = "crate::api::lenient")]
    pub making: Vec<String>,
}

impl Item {
    pub fn retired(&self) -> bool {
        self.state == "retired"
    }

    /// 今天不用看了：不再出，或下次是明天以後
    pub(crate) fn rests(&self) -> bool {
        let due = || self.due.as_deref().and_then(day_of);
        self.retired() || (self.state != "new" && due().is_some_and(|d| d > today()))
    }

    /// 清單右邊那欄：下次什麼時候
    pub fn when(&self) -> String {
        match self.state.as_str() {
            "retired" => "不再出".into(),
            "new" => "新的".into(),
            _ => match self.due.as_deref().and_then(day_of) {
                Some(d) => after(d - today()),
                None => String::new(),
            },
        }
    }

    /// 意思一段一段，前面帶哪個領域。領域從後端給的那幾個意思認；對不到的（後端換過編號或字、自己寫的）就只有字
    pub fn means(&self) -> Vec<(Option<&str>, &str)> {
        if self.zh.is_empty() {
            return Vec::new();
        }
        let of = |part: &str| -> Option<&str> {
            let mine = |s: &&Sense| s.zh.iter().any(|z| plain(z) == part);
            let all = |s: &&Sense| {
                part.split('、')
                    .all(|p| s.zh.iter().any(|z| plain(z).split('、').any(|z| z == p)))
            };
            (self.senses.iter().find(|s| s.say() == part))
                .or_else(|| self.senses.iter().find(mine))
                .or_else(|| self.senses.iter().find(all))?
                .tag()
        };
        if self.zh_from == "user" {
            return vec![(None, &self.zh)];
        }
        let parts = self.zh.split('；').map(|p| (of(p), p));
        let v: Vec<_> = parts.collect();
        // 都是一般的意思：不拆
        match v.iter().all(|(t, _)| t.is_none()) {
            true => vec![(None, &self.zh)],
            false => v,
        }
    }

    /// 後端給的新的一筆：意思不能變空白。挑過的意思在後端對不到了（字典改版換了編號），留原本存下來的字
    pub(crate) fn keep(&mut self, old: Option<&Item>) {
        if !self.zh.is_empty() {
            return;
        }
        match old.filter(|o| self.zh_picked && !o.zh.is_empty()) {
            Some(o) => (self.zh, self.zh_from) = (o.zh.clone(), o.zh_from.clone()),
            None => {
                if let Some(s) = self.senses.first() {
                    (self.zh, self.zh_from, self.zh_picked) = (s.say(), s.from.clone(), false);
                }
            }
        }
    }

    /// 後端配的例句；他存過的那句不再列一次
    pub fn more(&self) -> Vec<Line> {
        let mut out: Vec<Line> = Vec::new();
        for e in self.examples.iter().map(Example::line) {
            let same = |l: &Line| {
                let at = l.video_id.is_some() && l.start_ms.is_some();
                l.text.trim().eq_ignore_ascii_case(e.text.trim())
                    || (at && (&l.video_id, l.start_ms) == (&e.video_id, e.start_ms))
            };
            if !e.text.trim().is_empty() && !self.lines.iter().chain(&out).any(same) {
                out.push(e);
            }
        }
        out
    }

    /// 全部的句子：他存的在前面，再來是後端配的
    pub fn sentences(&self) -> Vec<Line> {
        self.lines.iter().cloned().chain(self.more()).collect()
    }

    /// 例句還在寫
    pub fn writing(&self) -> bool {
        self.making.iter().any(|m| m == "examples")
    }

    /// 圖還在畫；有一張先看著的不算
    pub fn drawing(&self) -> bool {
        self.illustration.is_none() && self.making.iter().any(|m| m == "picture")
    }

    /// 畫面開著時第 `beat` 次（每 20 秒一次）要不要再拿：例句幾秒就好，每次都拿；圖要幾分鐘，三次拿一次
    pub fn again(&self, beat: u32) -> bool {
        self.writing() || (self.drawing() && beat.is_multiple_of(3))
    }

    /// 例句、圖、歌換成新拿到的
    pub(crate) fn dress(
        &mut self,
        ex: &[Example],
        art: &Option<Illustration>,
        song: &Option<Song>,
        making: &[String],
    ) {
        self.examples = ex.to_vec();
        self.illustration.clone_from(art);
        self.song.clone_from(song);
        self.making = making.to_vec();
    }

    /// 單獨念這個字的連結（[`crate::audio::fetch`] 收的）
    pub fn sound(&self) -> Option<String> {
        sound(&self.word)
    }
}

/// 念一個字、一個片語；不能念就 None
pub fn sound(word: &str) -> Option<String> {
    crate::wiki_read::card_sound(None, word.trim())
}

/// 今天幾張
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Today {
    #[serde(deserialize_with = "nul")]
    pub due: u32,
    #[serde(deserialize_with = "nul")]
    pub new: u32,
    /// 今天還剩幾張
    #[serde(deserialize_with = "nul")]
    pub left: u32,
    /// 今天放不下、之後再排的
    #[serde(deserialize_with = "nul")]
    pub later: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct List {
    #[serde(deserialize_with = "nul")]
    pub today: Today,
    #[serde(deserialize_with = "crate::api::lenient")]
    pub items: Vec<Item>,
}

/// 按了各是幾天後
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Next {
    pub again: Option<f64>,
    pub hard: Option<f64>,
    pub good: Option<f64>,
}

/// 這次怎麼考
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Ask {
    /// 看字和原句，想意思
    #[default]
    Meaning,
    /// 原句挖掉那個字
    Cloze,
    /// 只放原句
    Listen,
}

/// 複習的一張單字卡
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WordCard {
    pub key: String,
    #[serde(deserialize_with = "nul")]
    pub heading: String,
    #[serde(deserialize_with = "nul")]
    pub claims: Vec<String>,
    #[serde(deserialize_with = "nul")]
    pub book_title: String,
    #[serde(deserialize_with = "nul")]
    pub is_new: bool,
    /// 上課答錯的字（`en:`）剪好的發音
    pub audio: Option<String>,
    #[serde(deserialize_with = "nul")]
    pub ask: String,
    pub next: Option<Next>,
    pub word: Option<Item>,
    /// 這一輪忘過，排在最後再出一次（這台自己記的）
    #[serde(deserialize_with = "nul")]
    pub again: bool,
}

impl WordCard {
    /// 考哪一句
    pub fn line(&self) -> Option<&Line> {
        self.word.as_ref()?.lines.first()
    }

    /// 翻面後看的兩句：存下來的那句，再配一句；沒有字幕句子的兩句都是後端配的
    pub fn backs(&self) -> Vec<Line> {
        let mut v = (self.word.as_ref()).map_or_else(Vec::new, Item::sentences);
        v.truncate(2);
        v
    }

    /// 照後端定的考；沒有原句、沒有聲音就退回前一種
    pub fn ask(&self) -> Ask {
        let line = self.line();
        let cloze = line.is_some_and(|l| l.at().is_some());
        match self.ask.as_str() {
            "listen" if line.is_some_and(|l| l.clip().is_some()) => Ask::Listen,
            "listen" | "cloze" if cloze => Ask::Cloze,
            _ => Ask::Meaning,
        }
    }

    /// 意思；還沒有是空的
    pub fn zh(&self) -> &str {
        match &self.word {
            Some(w) => &w.zh,
            None => self.claims.first().map_or("", String::as_str),
        }
    }

    /// 同 [`Item::means`]
    pub fn means(&self) -> Vec<(Option<&str>, &str)> {
        match &self.word {
            Some(w) => w.means(),
            None => (self.claims.first().map(|c| (None, c.as_str())).into_iter()).collect(),
        }
    }

    /// 上課答錯的字（`en:`）不能退出（後端也擋）
    pub fn can_retire(&self) -> bool {
        !self.key.starts_with("en:")
    }

    /// 單獨念這個字
    pub fn sound(&self) -> Option<String> {
        crate::wiki_read::card_sound(self.audio.as_deref(), &self.heading)
    }

    /// 鈕下面那行；這一輪第二次出的不寫（排程剛改過，不知道）
    pub fn next(&self, g: Grade) -> Option<String> {
        let n = self.next.filter(|_| !self.again)?;
        let d = match g {
            Grade::Again => n.again,
            Grade::Hard => n.hard,
            Grade::Good => n.good,
            Grade::Retire => None,
        }?;
        (d.is_finite() && d >= 0.).then(|| after(d.round() as i64))
    }

    /// 忘太多次了
    pub fn stuck(&self) -> bool {
        self.word.as_ref().is_some_and(|w| w.lapses >= MANY_LAPSES)
    }
}

/// GET /review?words=only
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct WordDeck {
    #[serde(deserialize_with = "nul")]
    pub today: Today,
    #[serde(deserialize_with = "crate::api::lenient")]
    pub cards: Vec<WordCard>,
}

/// 「今天」「明天」「11 天後」
pub fn after(days: i64) -> String {
    match days {
        ..=0 => "今天".into(),
        1 => "明天".into(),
        n => format!("{n} 天後"),
    }
}

/// 台北的第幾天（1970-01-01 是 0）
pub fn today() -> i64 {
    let s = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    (s as i64 + 8 * 3600).div_euclid(86_400)
}

/// ISO 8601 時間在台北是第幾天；讀不懂是 None
fn day_of(iso: &str) -> Option<i64> {
    let n = |a: usize, b: usize| iso.get(a..b)?.parse::<i64>().ok();
    let (y, m, d) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // 公曆換算（Howard Hinnant 的 days_from_civil）
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let day = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    if iso.len() == 10 {
        return Some(day);
    }
    let at = n(11, 13)? * 3600 + n(14, 16)? * 60;
    let rest = &iso[16..];
    let zone = match rest.rfind(['+', '-']) {
        Some(i) => {
            let (h, m) = rest[i + 1..]
                .split_once(':')
                .unwrap_or((&rest[i + 1..], "0"));
            let s = h.parse::<i64>().ok()? * 3600 + m.parse::<i64>().ok()? * 60;
            if rest.as_bytes()[i] == b'-' {
                -s
            } else {
                s
            }
        }
        None => 0,
    };
    Some(day + (at - zone + 8 * 3600).div_euclid(86_400))
}

/// 存一個字（POST /knowledge/words/mine）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewWord {
    pub client_id: String,
    pub word: String,
    pub sense_ids: Vec<String>,
    pub zh: Option<String>,
    pub line: Option<NewLine>,
    pub saved_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewLine {
    /// media、lesson、[`NATASHA`]、[`NOTE`]
    pub kind: String,
    #[serde(default)]
    pub video_id: Option<String>,
    /// 她說的、編輯寫的沒有時間
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_ms: Option<i64>,
    pub text: String,
    pub zh: Option<String>,
    pub surface: String,
    pub range: Option<(usize, usize)>,
}

/// 例句的中文最多這麼長
fn short(zh: &str) -> String {
    zh.chars().take(text::MAX_LINE).collect()
}

/// 一段中英夾雜的字是從哪來的：點了裡面的英文字，照這個存那句
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Said {
    /// media、[`NATASHA`]、[`NOTE`]
    pub kind: String,
    pub video_id: Option<String>,
    /// 影音庫找到的例句才有
    pub at: Option<(i64, i64)>,
    /// 後端給的中譯；她說的是 None，從字裡找
    pub zh: Option<String>,
}

impl Said {
    /// Natasha 說的；在影音那頁帶著是哪一集
    pub fn natasha(video_id: Option<&str>) -> Said {
        Said {
            kind: NATASHA.into(),
            video_id: video_id.map(str::to_owned),
            ..Said::default()
        }
    }
}

impl Line {
    /// 點了單字庫裡這句的別的字：影音庫找到的照那一集那幾秒存（聽得到原句），其他是一句話
    pub fn said(&self) -> Said {
        let at = self.start_ms.zip(self.end_ms);
        let cue = at.filter(|_| self.video_id.is_some());
        let kind = match (cue, self.kind.as_str()) {
            (Some(_), "lesson") => "lesson",
            (Some(_), _) => "media",
            (None, NATASHA) => NATASHA,
            (None, _) => NOTE,
        };
        Said {
            kind: kind.into(),
            video_id: self.video_id.clone(),
            at: cue,
            zh: self.zh.clone(),
        }
    }

    /// 同一句（跟後端一樣認：同一集同一個開始時間，沒有時間就比字）
    fn same(&self, video_id: &Option<String>, start_ms: Option<i64>, text: &str) -> bool {
        self.video_id == *video_id
            && self.start_ms == start_ms
            && (start_ms.is_some() || self.text == text)
    }

    fn is(&self, l: &NewLine) -> bool {
        self.same(&l.video_id, l.start_ms, &l.text)
    }
}

impl NewLine {
    /// 一段字裡點到的那句；只點到一個字、一個片語（不成句）是 None
    pub fn said(from: &Said, s: &text::Spot, p: &Pick) -> Option<NewLine> {
        s.whole.then(|| NewLine {
            kind: from.kind.clone(),
            video_id: from.video_id.clone(),
            start_ms: from.at.map(|a| a.0.max(0)),
            end_ms: from
                .at
                .map(|a| a.1.clamp(a.0.max(0), a.0.max(0) + MAX_CLIP_MS)),
            text: s.text.clone(),
            zh: (from.zh.as_deref().or(s.zh.as_deref()))
                .filter(|z| !z.trim().is_empty())
                .map(short),
            surface: p.text(&s.text),
            range: Some(clip(&s.text, &p.range()).1),
        })
    }

    /// 字幕的一句：選的字、中譯（有就帶）
    pub fn cue(video_id: &str, cue: &crate::media::Cue, zh: Option<&str>, p: &Pick) -> NewLine {
        let (text, range) = clip(&cue.text, &p.range());
        let start = cue.start_ms.max(0);
        NewLine {
            kind: "media".into(),
            video_id: Some(video_id.into()),
            start_ms: Some(start),
            end_ms: Some(start + cue.dur_ms.clamp(0, MAX_CLIP_MS)),
            text,
            zh: zh.filter(|z| !z.trim().is_empty()).map(short),
            surface: p.text(&cue.text),
            range: Some(range),
        }
    }

    /// 聽力教材的詞：例句有時間才帶（沒有時間就對不到是哪一句）
    pub fn lesson(video_id: &str, t: &crate::media::Term) -> Option<NewLine> {
        let e = t.example.as_ref()?;
        let start = e.start_ms()?;
        let hit = crate::media::term_hit(&e.en, &t.word);
        let (text, range) = clip(&e.en, &hit.clone().unwrap_or(0..0));
        let end = e.end_ms().unwrap_or(start);
        Some(NewLine {
            kind: "lesson".into(),
            video_id: Some(video_id.into()),
            start_ms: Some(start),
            end_ms: Some(end.min(start + MAX_CLIP_MS)),
            text,
            zh: e.zh.as_deref().map(short),
            surface: hit.clone().map_or(t.word.clone(), |r| e.en[r].to_owned()),
            range: hit.map(|_| range),
        })
    }
}

/// 要存的字，連畫面上先看得到的那張卡要的東西
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    pub body: NewWord,
    pub look: Lookup,
    /// 那集的名字、聲音（後端收到前先用這個放）
    pub title: Option<String>,
    pub audio_url: Option<String>,
    /// 還沒查到就按了存：送之前先去查。先記著，這時關掉 App 也不會丟
    #[serde(default)]
    ask: Option<Unsure>,
}

/// 要查什麼（那句和位置在 [`NewLine`]）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Unsure {
    /// 畫面上的原樣
    text: String,
    /// 後端的字典還在準備：第一次聽到這句是什麼時候（epoch 秒）
    soon: Option<i64>,
    /// 後端查字出錯幾次
    failed: u32,
}

impl Draft {
    /// `picked`：點了第幾個意思。`zh`：自己寫的，有就用它
    pub fn new(look: Lookup, picked: &HashSet<usize>, zh: &str, line: Option<NewLine>) -> Draft {
        let zh: String = zh.trim().chars().take(MAX_ZH).collect();
        let ids = (look.senses.iter().enumerate())
            .filter(|(i, s)| picked.contains(i) && !s.id.is_empty())
            .map(|(_, s)| s.id.clone());
        Draft {
            body: NewWord {
                client_id: crate::api::new_client_id(),
                word: look.word.clone(),
                sense_ids: ids.collect(),
                zh: (!zh.is_empty()).then_some(zh),
                line,
                saved_at: crate::api::utc_now(),
            },
            look,
            title: None,
            audio_url: None,
            ask: None,
        }
    }

    /// 還沒查到意思就存。`text`：畫面上的原樣；`here`：這台先知道的；`zh`：自己寫的
    pub fn unsure(text: &str, mut here: Lookup, zh: &str, line: Option<NewLine>) -> Draft {
        if here.word.trim().is_empty() {
            here.word = text::plain(text);
        }
        let mut d = Draft::new(here, &HashSet::new(), zh, line);
        d.ask = Some(Unsure {
            text: text.into(),
            soon: None,
            failed: 0,
        });
        d
    }

    /// 小卡按了存。存過這句、又沒改意思是 None。`mine`：存過的那張；`sure`：查到了（不然先記下來，送之前再去查）；
    /// `text`：畫面上的原樣
    pub fn card(
        look: Lookup,
        mine: Option<&Item>,
        picked: &HashSet<usize>,
        zh: &str,
        line: Option<NewLine>,
        sure: bool,
        text: &str,
    ) -> Option<Draft> {
        let none = HashSet::new();
        let (mut picked, mut zh) = (picked, zh.trim().to_owned());
        if let Some(i) = mine.filter(|i| !i.changed(&look.senses, picked, &zh)) {
            if i.has_line(line.as_ref()) {
                return None;
            }
            // 打勾的是現在用的：只多一句，意思不動
            (picked, zh) = (&none, String::new());
        }
        let on: Vec<&Sense> = (look.senses.iter().enumerate())
            .filter(|(k, _)| picked.contains(k))
            .map(|(_, s)| s)
            .collect();
        // 斷網時從字表來的意思沒有編號：當成自己寫的
        if zh.is_empty() && on.iter().any(|s| s.id.is_empty()) {
            zh = on.iter().map(|s| s.say()).collect::<Vec<_>>().join("；");
        }
        Some(if sure || !picked.is_empty() {
            Draft::new(look, picked, &zh, line)
        } else {
            Draft::unsure(text, look, &zh, line)
        })
    }

    /// 查到了：換成原形、意思、句子裡的範圍
    fn known(&mut self, look: Lookup) {
        self.ask = None;
        if look.word.trim().is_empty() {
            return;
        }
        self.body.word = look.word.clone();
        if let (Some(l), Some((a, b))) = (self.body.line.as_mut(), look.range) {
            let hit: String = l.text.chars().skip(a).take(b.saturating_sub(a)).collect();
            if !hit.is_empty() {
                (l.surface, l.range) = (hit, Some((a, b)));
            }
        }
        // 查到的沒有意思，就留這台知道的
        if !look.senses.is_empty() || self.look.word != look.word {
            self.look = look;
        }
    }

    /// 聽力教材的詞：意思用教材寫好的
    pub fn lesson(video_id: &str, t: &crate::media::Term) -> Draft {
        let look = Lookup {
            word: text::plain(&t.word),
            part_of_speech: t.pos.trim().to_owned(),
            senses: vec![Sense {
                pos: t.pos.trim().to_owned(),
                zh: vec![t.zh.trim().to_owned()],
                from: "lesson".into(),
                ..Sense::default()
            }],
            ..Lookup::default()
        };
        Draft::new(look, &HashSet::new(), "", NewLine::lesson(video_id, t))
    }

    /// 後端收到之前，清單裡先放的那張
    fn item(&self, id: i64) -> Item {
        let (b, l) = (&self.body, &self.look);
        let mut i = Item {
            id,
            word: b.word.clone(),
            ipa: l.ipa.clone(),
            pos: l.part_of_speech.clone(),
            cefr_level: l.cefr_level.clone(),
            senses: l.senses.clone(),
            forms: l.forms.clone(),
            state: "new".into(),
            saved_at: b.saved_at.clone(),
            lines: self.line().into_iter().collect(),
            ..Item::default()
        };
        if let Some(s) = l.senses.first() {
            (i.zh, i.zh_from) = (s.say(), s.from.clone());
        }
        mean(&mut i, b.zh.as_deref(), &b.sense_ids, None);
        i
    }

    fn line(&self) -> Option<Line> {
        let l = self.body.line.as_ref()?;
        Some(Line {
            id: 0,
            kind: l.kind.clone(),
            video_id: l.video_id.clone(),
            title: self.title.clone(),
            start_ms: l.start_ms,
            end_ms: l.end_ms,
            text: l.text.clone(),
            zh: l.zh.clone(),
            range: l.range,
            audio_url: self.audio_url.clone(),
        })
    }
}

/// 挑的意思寫成什麼：（字，從哪來）
type Meant = (String, String);

/// 挑的那幾個意思連成一段
fn said(senses: &[Sense], ids: &[String]) -> Option<Meant> {
    let of: Vec<&Sense> = (senses.iter()).filter(|s| ids.contains(&s.id)).collect();
    let zh = of.iter().map(|s| s.say()).collect::<Vec<_>>().join("；");
    Some((zh, of.first()?.from.clone()))
}

/// 換意思：自己寫的優先，再來是點的那幾個（`keep`：點的當時的字，編號對不到就用它）；都沒有就不動
fn mean(i: &mut Item, zh: Option<&str>, ids: &[String], keep: Option<&Meant>) {
    if let Some(z) = zh.filter(|z| !z.is_empty()) {
        (i.zh, i.zh_from, i.zh_picked) = (z.into(), "user".into(), true);
    } else if let Some((zh, from)) = said(&i.senses, ids).or_else(|| keep.cloned()) {
        (i.zh, i.zh_from, i.zh_picked) = (zh, from, true);
    }
}

/// 評一張回的
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub(crate) struct Graded {
    pub prev_due: Option<String>,
    pub due: Option<String>,
    pub interval_days: Option<f64>,
    /// 沒給是舊的後端：算了
    pub applied: Option<bool>,
}

#[derive(Deserialize)]
struct SavedAs {
    /// added、line_added、same、cancelled（收回的比較早到）
    #[serde(default, deserialize_with = "nul")]
    result: String,
    /// 收回的比較早到、重送時那個字已經刪了：null
    #[serde(default)]
    item: Option<Item>,
}

impl Client {
    /// 查一個字。`at`：在哪一集、幾毫秒。背景執行緒叫
    pub fn word_look(
        &self,
        text: &str,
        sentence: Option<&str>,
        at: Option<(&str, i64)>,
    ) -> Result<Vec<Lookup>> {
        let mut q = vec![("text", text.to_owned())];
        if let Some(s) = sentence.filter(|s| s.chars().count() <= text::MAX_LINE) {
            q.push(("sentence", s.into()));
        }
        if let Some((v, ms)) = at {
            q.push(("video_id", v.into()));
            q.push(("start_ms", ms.to_string()));
        }
        let v: Vec<Lookup> = crate::api::lenient_vec(self.get_json(WORDS, &q)?);
        // 還沒有查字的後端不認得 text，回整份字表：不是查到
        match v.len() {
            0 => Err(ApiError::Parse("沒有查到".into())),
            1..=20 => Ok(v),
            _ => Err(ApiError::Http(404)),
        }
    }

    fn words_mine(&self) -> Result<List> {
        self.get_json(MINE, &[])
    }

    fn word_save(&self, w: &NewWord) -> Result<(bool, Option<Item>)> {
        let r: SavedAs = check_detail(self.post(MINE, w)?)?.body_mut().read_json()?;
        Ok((r.result == "added", r.item))
    }

    fn word_unsave(&self, client_id: &str) -> Result<()> {
        let r = (self.agent())
            .delete(self.url(MINE))
            .query("client_id", client_id)
            .header("Authorization", self.bearer()?)
            .call()?;
        check_detail(r).map(|_| ())
    }

    fn word_edit(&self, id: i64, body: &serde_json::Value) -> Result<Item> {
        let r = (self.agent())
            .patch(self.url(&format!("{MINE}/{id}")))
            .header("Authorization", self.bearer()?)
            .send_json(body)?;
        Ok(check_detail(r)?.body_mut().read_json()?)
    }

    /// `client_id`：之後拿它 [`Client::word_unsave`] 整張放回來（句子、意思、複習進度）
    fn word_delete(&self, id: i64, client_id: Option<&str>) -> Result<()> {
        let r = (self.agent())
            .delete(self.url(&format!("{MINE}/{id}")))
            .query_pairs(client_id.map(|c| ("client_id", c)))
            .header("Authorization", self.bearer()?)
            .call()?;
        check_detail(r).map(|_| ())
    }

    /// 今天的單字；`more`：做完了再給幾張
    fn word_deck(&self, more: Option<u32>) -> Result<WordDeck> {
        let mut q = vec![("words", "only".to_owned())];
        q.extend(more.map(|n| ("more", n.to_string())));
        let mut d: WordDeck = self.get_json(REVIEW, &q)?;
        // 還不認得 words=only 的後端會把書的章也給來
        (d.cards).retain(|c| c.key.starts_with("word:") || c.key.starts_with("en:"));
        Ok(d)
    }

    fn word_grade(&self, body: &serde_json::Value) -> Result<Graded> {
        Ok(check_detail(self.post(REVIEW, body)?)?
            .body_mut()
            .read_json()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tests::{client, reply, serve_many};
    use crate::media::{Cue, Term};

    #[test]
    fn 查字_帶上那句和那集_空的欄位讀得懂() {
        let two = r#"[{"word":"look forward to","part_of_speech":"phrase","cefr_level":null,"ipa":null,
            "senses":[{"id":"s1","pos":"phrase","zh":["期待","盼望"],"en":null,"from":"dict","weak":true}],
            "forms":["look forward to"],"range":[4,22],"mine":null},
            {"word":"look","senses":[],"forms":null,"range":null,
             "mine":{"id":57,"state":"learning","due":null,"has_line":true}}]"#;
        let (base, h) = serve_many(vec![reply("200 OK", "", two.as_bytes())]);
        let at = Some(("v1", 900));
        let v = client(&base)
            .word_look("looking forward to", Some("I'm looking forward to it."), at)
            .unwrap();
        let req = h.join().unwrap().remove(0);
        for part in [
            "get /knowledge/words?text=looking",
            "sentence=i",
            "video_id=v1",
            "start_ms=900",
        ] {
            assert!(req.contains(part), "{part}：{req}");
        }
        assert_eq!((v.len(), v[0].range), (2, Some((4, 22))));
        assert_eq!(v[0].senses[0].label(), "片語 · 字典，可能不準");
        assert!(v[1].mine.as_ref().is_some_and(|m| m.has_line));
        // 還沒有查字的後端回整份字表：不當成查到
        let all = format!("[{}]", [r#"{"word":"a"}"#; 21].join(","));
        let (base, h) = serve_many(vec![reply("200 OK", "", all.as_bytes())]);
        assert!(client(&base).word_look("want", None, None).is_err());
        h.join().unwrap();
    }

    #[test]
    fn 斷網查字_先看我的單字再看字表_都沒有就只有字() {
        let dict: Vec<VocabWord> = serde_json::from_str(
            r#"[{"word":"Want","part_of_speech":"verb","cefr_level":"a1","zh":"要、希望","ipa":"wɒnt"},
                {"word":"bare","part_of_speech":"adjective","zh":null}]"#,
        )
        .unwrap();
        let l = Lookup::here("want", &[], &dict);
        assert_eq!((&*l.word, l.senses[0].say()), ("Want", "要、希望".into()));
        assert!(Lookup::here("Bare", &[], &dict).senses.is_empty());
        let none = Lookup::here("Zyx’s", &[], &dict);
        assert_eq!((&*none.word, none.senses.len()), ("zyx's", 0));
        let own = Item {
            id: 7,
            word: "want".into(),
            forms: vec!["wanted".into()],
            zh: "想要".into(),
            ..Item::default()
        };
        let l = Lookup::here("Wanted", &[own], &dict);
        assert_eq!((&*l.word, l.mine.unwrap().id), ("want", 7));
    }

    #[test]
    fn 存的內容_字元位置_最長二十秒_意思照點的() {
        let cue = Cue {
            start_ms: 9000,
            dur_ms: 60_000,
            text: "看，I was thrilled.".into(),
            is_ad: false,
        };
        let p = Pick::at(&cue.text, cue.text.find("thrilled").unwrap()).unwrap();
        let line = NewLine::cue("v1", &cue, Some("我很興奮"), &p);
        assert_eq!((line.start_ms, line.end_ms), (Some(9000), Some(29_000)));
        assert_eq!((line.range, &*line.surface), (Some((8, 16)), "thrilled"));
        let look: Lookup = serde_json::from_str(
            r#"{"word":"thrilled","senses":[{"id":"s1","zh":["興奮的"]},{"id":"s2","zh":["激動的"]}]}"#,
        )
        .unwrap();
        let none = HashSet::new();
        let d = Draft::new(look.clone(), &HashSet::from([1]), " ", Some(line));
        assert_eq!(
            (d.body.sense_ids.join(","), &d.body.zh),
            ("s2".into(), &None)
        );
        let i = d.item(-1);
        assert_eq!((&*i.zh, i.zh_picked), ("激動的", true));
        assert_eq!(&i.lines[0].text[i.lines[0].at().unwrap()], "thrilled");
        // 沒點：先放第一個，之後翻面請他挑
        let i = Draft::new(look.clone(), &none, "", None).item(-1);
        assert_eq!((&*i.zh, i.zh_picked), ("興奮的", false));
        let i = Draft::new(look, &HashSet::from([0]), "我寫的", None).item(-1);
        assert_eq!((&*i.zh, &*i.zh_from), ("我寫的", "user"));
    }

    #[test]
    fn 領域寫在意思前面_沒給_空的_舊的標記都讀得懂() {
        let v: Lookup = serde_json::from_str(
            r#"{"word":"latch","senses":[
                {"id":"d9","pos":null,"zh":["[計] 閂鎖"],"field":"電腦","from":"dict","weak":true},
                {"id":"p1","pos":"phrase","zh":["抓住"],"from":"dict","weak":true},
                {"id":"s1","pos":"noun","zh":["門閂","插銷"],"field":null,"from":"dict"},
                {"id":"s2","pos":"verb","zh":["閂上"],"field":" ","from":"dict"},
                {"id":"s3","pos":null,"zh":["[醫] 夾閂"],"from":"dict","weak":true}]}"#,
        )
        .unwrap();
        let rows: Vec<_> = (v.senses.iter())
            .map(|s| (s.tag(), s.say(), s.label()))
            .collect();
        let want = [
            // 後端照這集排在最前面的，不因為 weak 又排到後面
            (Some("電腦"), "閂鎖", "字典"),
            (None, "門閂、插銷", "名詞 · 字典"),
            (None, "閂上", "動詞 · 字典"),
            (None, "抓住", "片語 · 字典，可能不準"),
            (Some("醫學"), "夾閂", "字典"),
        ]
        .map(|(t, z, l)| (t, z.to_owned(), l.to_owned()));
        assert_eq!(rows, want);
    }

    #[test]
    fn 我的單字認得出是哪個領域_對不到編號照存下來的字_不變空白() {
        let old: Item = serde_json::from_str(
            r#"{"id":7,"word":"latch","zh":"門閂、插銷；[計] 閂鎖","zh_from":"dict","zh_picked":true,
                "senses":[{"id":"s1","zh":["門閂","插銷"],"from":"dict"},
                          {"id":"f1","zh":["閂鎖"],"field":"電腦","from":"dict"}]}"#,
        )
        .unwrap();
        assert_eq!(old.means(), [(None, "門閂、插銷"), (Some("電腦"), "閂鎖")]);
        // 後端的意思換了編號、換了字：字照舊，只是認不出領域
        let mut moved = old.clone();
        moved.senses = vec![Sense {
            id: "x".into(),
            zh: vec!["別的".into()],
            ..Sense::default()
        }];
        assert_eq!(moved.means(), [(None, "門閂、插銷；閂鎖")]);
        // 後端自己也對不到、給空的：留原本的
        let mut blank = moved.clone();
        blank.zh.clear();
        blank.keep(Some(&old));
        assert_eq!(blank.zh, "門閂、插銷；閂鎖");
        // 這台也沒有舊的（換手機）：先放第一個，之後請他再挑
        blank.zh.clear();
        blank.keep(None);
        assert_eq!((&*blank.zh, blank.zh_picked), ("別的", false));
        // 自己寫的跟某個領域的意思一樣也不加標
        let own = Item {
            zh: "閂鎖".into(),
            zh_from: "user".into(),
            ..old
        };
        assert_eq!(own.means(), [(None, "閂鎖")]);
    }

    #[test]
    fn 小卡按存_沒改就不存_只多一句時意思不動_沒編號的意思當自己寫的() {
        let s = |id: &str, zh: &str| Sense {
            id: id.into(),
            zh: vec![zh.into()],
            ..Sense::default()
        };
        let look = |id: &str| Lookup {
            word: "lifeline".into(),
            senses: vec![s(id, "救生索"), s("b", "生命線")],
            ..Lookup::default()
        };
        let i = Item {
            word: "lifeline".into(),
            zh: "救生索".into(),
            zh_from: "dict".into(),
            ..Item::default()
        };
        let (now, new) = (HashSet::from([0]), HashSet::from([1]));
        let line = || {
            let s = text::spot("He was thrown a lifeline again.", 17).unwrap();
            NewLine::said(&Said::natasha(None), &s, &s.pick)
        };
        let card = |id, mine, on, zh, l| Draft::card(look(id), mine, on, zh, l, true, "lifeline");
        assert!(card("a", Some(&i), &now, " ", None).is_none());
        // 多一句：不帶意思，後端才不會重設
        let d = card("a", Some(&i), &now, "", line()).unwrap();
        assert!(d.body.line.is_some() && d.body.sense_ids.is_empty() && d.body.zh.is_none());
        let d = card("a", Some(&i), &new, "", None).unwrap();
        assert_eq!(d.body.sense_ids, ["b"]);
        let d = card("a", Some(&i), &now, "我寫的", None).unwrap();
        assert_eq!(d.body.zh.as_deref(), Some("我寫的"));
        let d = card("", None, &now, "", None).unwrap();
        assert_eq!(d.body.zh.as_deref(), Some("救生索"));
        // 還沒查到、也沒挑：先記下來
        let d = Draft::card(
            look("a"),
            None,
            &HashSet::new(),
            "",
            None,
            false,
            "lifelines",
        );
        assert!(d.unwrap().ask.is_some());
    }

    #[test]
    fn 她說的那句沒有時間_影音庫的例句照那幾秒存_不成句只存字() {
        let body = "用在口語：The loan threw the company a lifeline. 那筆貸款救了公司一命。lifeline 是名詞";
        let s = text::spot(body, body.find("lifeline").unwrap()).unwrap();
        let l = NewLine::said(&Said::natasha(Some("v1")), &s, &s.pick).unwrap();
        let v = serde_json::to_value(&l).unwrap();
        assert_eq!(v["kind"], "natasha");
        assert_eq!(v["video_id"], "v1");
        assert_eq!(v["zh"], "那筆貸款救了公司一命。");
        assert_eq!(v["range"], serde_json::json!([29, 37]));
        assert!(
            v.get("start_ms").is_none() && v.get("end_ms").is_none(),
            "{v}"
        );
        // 夾在中文裡的一個字：沒有句子
        let s = text::spot(body, body.rfind("lifeline").unwrap()).unwrap();
        assert!(NewLine::said(&Said::natasha(None), &s, &s.pick).is_none());

        let ex = Line {
            kind: "video".into(),
            video_id: Some("v2".into()),
            start_ms: Some(5000),
            end_ms: Some(90_000),
            zh: Some("後端的".into()),
            ..Line::default()
        };
        let s = text::spot("She seized the opportunity.", 5).unwrap();
        let l = NewLine::said(&ex.said(), &s, &s.pick).unwrap();
        assert_eq!(
            (&*l.kind, l.start_ms, l.end_ms),
            ("media", Some(5000), Some(25_000))
        );
        assert_eq!((l.zh.as_deref(), &*l.surface), (Some("後端的"), "seized"));
        let ed = Line {
            kind: "editor".into(),
            ..Line::default()
        };
        assert_eq!((ed.said().kind, ed.said().at), (NOTE.into(), None));
        // 存回來的再點別的字，還是她說的
        let hers = Line {
            kind: NATASHA.into(),
            video_id: Some("v1".into()),
            title: Some("TED".into()),
            ..Line::default()
        };
        assert_eq!(hers.said(), Said::natasha(Some("v1")));
        assert_eq!(hers.source().as_deref(), Some("Natasha 說的 · TED"));
    }

    #[test]
    fn 教材的詞_意思例句時間都帶進去_沒時間的只存字() {
        let t: Term = serde_json::from_str(
            r#"{"word":"token","pos":"n","zh":"字塊",
                "example":{"sentence":"It makes tokens now.","zh":"現在","start":1.5,"end":3.0}}"#,
        )
        .unwrap();
        let d = Draft::lesson("v1", &t);
        let l = d.body.line.clone().unwrap();
        assert_eq!(
            (&*l.kind, l.start_ms, l.end_ms),
            ("lesson", Some(1500), Some(3000))
        );
        assert_eq!((&*l.surface, l.range), ("tokens", Some((9, 15))));
        let i = d.item(-1);
        assert_eq!((&*i.zh, i.zh_picked), ("字塊", false));
        let t = Term { example: None, ..t };
        assert!(Draft::lesson("v1", &t).body.line.is_none());
    }

    #[test]
    fn 考法_沒有原句或聲音就退回前一種() {
        let card = |ask: &str, lines: &str| -> Ask {
            serde_json::from_str::<WordCard>(&format!(
                r#"{{"key":"word:1","ask":"{ask}","word":{{"id":1,"lines":[{lines}]}}}}"#
            ))
            .unwrap()
            .ask()
        };
        let full = r#"{"text":"I ran.","range":[2,5],"start_ms":0,"end_ms":900,"audio_url":"/a"}"#;
        let mute = r#"{"text":"I ran.","range":[2,5],"start_ms":0,"end_ms":900,"audio_url":null}"#;
        let bad = r#"{"text":"I ran.","range":[2,50]}"#;
        assert_eq!(card("listen", full), Ask::Listen);
        assert_eq!(card("listen", mute), Ask::Cloze);
        assert_eq!(card("cloze", mute), Ask::Cloze);
        assert_eq!(card("cloze", bad), Ask::Meaning);
        assert_eq!(card("listen", ""), Ask::Meaning);
        assert_eq!(card("meaning", full), Ask::Meaning);
    }

    #[test]
    fn 下次什麼時候_照台北的日子() {
        assert_eq!(day_of("1970-01-01T00:00:00+08:00"), Some(0));
        assert_eq!(day_of("1970-01-01T16:00:00Z"), Some(1));
        assert_eq!(day_of("1970-01-01T15:59:59.5Z"), Some(0));
        assert_eq!(
            day_of("2026-12-29T00:00:00+08:00"),
            day_of("2026-12-28T16:30:00+00:00")
        );
        assert_eq!(day_of("2024-03-01"), day_of("2024-02-29").map(|d| d + 1));
        for bad in ["", "昨天", "2026-13-01", "2026-12-29Txx"] {
            assert_eq!(day_of(bad), None, "{bad}");
        }
        assert_eq!(after(-3) + &after(1) + &after(11), "今天明天11 天後");
        assert_eq!(day_of(&crate::api::utc_now()), Some(today()));
        let mut c: WordCard =
            serde_json::from_str(r#"{"key":"word:1","next":{"again":1,"hard":8,"good":null}}"#)
                .unwrap();
        assert_eq!(c.next(Grade::Again).as_deref(), Some("明天"));
        assert_eq!(c.next(Grade::Hard).as_deref(), Some("8 天後"));
        assert_eq!(c.next(Grade::Good), None);
        // 第二次出的不寫天數
        c.again = true;
        assert_eq!(c.next(Grade::Again), None);
    }

    /// 後端給的樣子：領域的標記在字前面、沒有詞性、`weak`；給人看的意思不帶方括號，標記寫在小標
    #[test]
    fn 專業領域的意思排後面_方括號不放進卡片() {
        let l: Lookup = serde_json::from_str(
            r#"{"word":"stack","senses":[
            {"id":"f1","pos":null,"zh":["[計] 堆疊"],"from":"dict","weak":true},
            {"id":"f2","pos":null,"zh":["[網絡] 棧"],"from":"dict","weak":true},
            {"id":"s1","pos":"verb","zh":["堆疊","疊起來"],"from":"dict"},
            {"id":"p1","pos":"phrase","zh":["堆起來"],"from":"dict","weak":true}]}"#,
        )
        .unwrap();
        let seen: Vec<_> = l.senses.iter().map(|s| (s.say(), s.label())).collect();
        let want = [
            ("堆疊、疊起來", "動詞 · 字典"),
            ("堆疊", "字典"),
            ("棧", "字典"),
            ("堆起來", "片語 · 字典，可能不準"),
        ];
        assert_eq!(seen, want.map(|(a, b)| (a.to_owned(), b.to_owned())));
        let tags: Vec<_> = l.senses.iter().map(Sense::tag).collect();
        assert_eq!(tags, [None, Some("電腦"), Some("網絡"), None]);
        // 選了領域的、清單和字表給的整串也不帶
        let picked = HashSet::from([1]);
        let i = Draft::new(l, &picked, "", None).item(-1);
        assert_eq!(i.zh, "堆疊");
        let i: Item = serde_json::from_str(r#"{"zh":"[計] 堆疊；疊 [a] [醫]片"}"#).unwrap();
        assert_eq!(i.zh, "堆疊；疊 [a] 片");
        let w: VocabWord = serde_json::from_str(r#"{"word":"stack","zh":"[計] 堆疊"}"#).unwrap();
        assert_eq!(w.zh.as_deref(), Some("堆疊"));
        let w: VocabWord = serde_json::from_str(r#"{"word":"stack","zh":null}"#).unwrap();
        assert_eq!(w.zh, None);
    }

    #[test]
    fn 單字歌_整首放_沒寫誰做的不放() {
        let read = |song: &str| {
            let j = format!(r#"{{"id":1,"word":"thrive","song":{song}}}"#);
            serde_json::from_str::<Item>(&j).unwrap()
        };
        let by = r#""credit":{"text":"ACE Music","url":"https://acemusic.ai"}"#;
        let i = read(&format!(
            r#"{{"id":9,"url":"/static/songs/9.mp3","language":"en","words":["thrive","brisk"],"ai":true,
            "lines":[{{"en":"We thrive","zh":"我們長得好"}},{{"en":"So brisk","zh":null}},7],{by}}}"#
        ));
        let s = i.song.as_ref().unwrap();
        assert_eq!(
            (s.lines.len(), &*s.about()),
            (2, "AI 唱的，用到 thrive、brisk")
        );
        let c = s.credit.as_ref().unwrap();
        assert_eq!((&*c.text, &*c.url), SONG_BY);
        // 整首放，不像原句只放 20 秒
        let l = s.line();
        assert_eq!(l.clip(), Some(("/static/songs/9.mp3", 0, MAX_SONG_MS)));
        assert_eq!(
            (l.play_label(), Line::default().play_label()),
            ("聽歌", "聽原句")
        );
        assert_eq!(
            serde_json::from_str::<Item>(&serde_json::to_string(&i).unwrap()).unwrap(),
            i
        );
        for bad in [
            "null".into(),
            "3".into(),
            r#"{"url":"/static/a.mp3"}"#.into(),
            r#"{"url":"/static/a.mp3","credit":{"text":" ","url":"https://a.b"}}"#.into(),
            r#"{"url":"/static/a.mp3","credit":{"text":"A","url":"javascript:x"}}"#.into(),
            format!(r#"{{"url":"https://a.b/c.mp3",{by}}}"#),
            format!(r#"{{"url":null,{by}}}"#),
        ] {
            assert!(read(&bad).song.is_none(), "{bad}");
        }
    }

    #[test]
    fn 例句和圖_舊的後端照舊_新的讀得到_壞的那一筆丟掉() {
        let read = |j: &str| serde_json::from_str::<Item>(j).unwrap();
        // 舊的：examples 是空的，其他沒有
        let old = read(r#"{"id":1,"word":"thrive","examples":[]}"#);
        assert!(old.more().is_empty() && old.illustration.is_none() && !old.again(0));
        let i = read(
            r#"{"id":1,"word":"thrive","lines":[{"video_id":"v1","start_ms":900,"text":"They thrive."}],
            "examples":[
              {"en":"They thrive.","zh":"重複的","from":"video","video_id":"v1","start_ms":900},
              {"en":"Plants thrive here.","zh":"植物在這裡長得好。","range":[7,13],"from":"video","video_id":"v2",
               "title":"TED","start_ms":5000,"end_ms":8000,"audio_url":"/knowledge/audio/v2"},
              {"en":"Kids thrive on praise.","zh":"","range":"壞的","from":"editor","video_id":null,"title":null,"start_ms":null,"end_ms":null,"audio_url":null},
              {"en":"plants thrive here. ","from":"editor"}, {"en":""}, 7],
            "illustration":{"title":"thrive：茁壯","desc":"盆栽","svg":null,"image":"/static/w/1.webp","ai":true},
            "making":["examples",3,"picture"]}"#,
        );
        let v = i.more();
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].at(), Some(7..13));
        assert!(v[0].clip().is_some() && v[0].source().as_deref() == Some("影音庫 · TED · 0:05"));
        assert!(v[1].clip().is_none() && v[1].source().as_deref() == Some("編輯寫的"));
        assert!(v[1].at().is_none() && i.lines[0].source().is_none());
        assert_eq!(v[1].zh, None);
        assert_eq!(i.sentences().len(), 3);
        // 小卡：正在看的那句不再列
        let two = i.others(Some(&NewLine {
            kind: "media".into(),
            video_id: Some("v1".into()),
            start_ms: Some(900),
            end_ms: None,
            text: String::new(),
            zh: None,
            surface: String::new(),
            range: None,
        }));
        assert_eq!(two.len(), 2);
        assert_eq!(two[0].text, "Plants thrive here.");
        // 圖有了，還在重畫也先看著
        assert!(i.writing() && !i.drawing() && i.again(1));
        // 存進 words-list.json 再讀回來一樣
        assert_eq!(read(&serde_json::to_string(&i).unwrap()), i);
        for bad in [
            r#""x""#,
            "null",
            r#"{"title":"只有字"}"#,
            r#"{"image":"https://a.b/c.png"}"#,
            r#"{"svg":"<svg onload=x></svg>"}"#,
        ] {
            let j = format!(
                r#"{{"id":1,"word":"a","examples":null,"illustration":{bad},"making":["picture"]}}"#
            );
            let i = read(&j);
            assert!(i.illustration.is_none() && i.drawing(), "{bad}");
            assert!(i.again(3) && !i.again(1));
        }
    }

    #[test]
    fn 翻面有例句_沒有字幕句子的用後端配的_沒翻面不說() {
        let card = |lines: &str| -> WordCard {
            serde_json::from_str(&format!(
                r#"{{"key":"word:1","heading":"thrive","ask":"meaning","word":{{"id":1,"word":"thrive","zh":"茁壯","lines":[{lines}],
                "examples":[{{"en":"One thrives."}},{{"en":"Two thrive."}},{{"en":"Three thrive."}}],
                "illustration":{{"image":"/static/a.webp"}}}}}}"#
            ))
            .unwrap()
        };
        let text = |c: &WordCard| c.backs().into_iter().map(|l| l.text).collect::<Vec<_>>();
        let c = card("");
        assert_eq!(text(&c), ["One thrives.", "Two thrive."]);
        assert_eq!((c.line(), c.ask()), (None, Ask::Meaning));
        assert_eq!(c.seen(true), "複習單字：thrive 茁壯 One thrives.");
        assert_eq!(c.seen(false), "複習單字：thrive，還沒翻面");
        let c = card(r#"{"text":"Mine."}"#);
        assert_eq!(text(&c), ["Mine.", "One thrives."]);
        assert!(WordCard::default().backs().is_empty());
    }
}
