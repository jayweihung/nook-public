//! 影音頁的「聽力測驗」「單字庫」（網頁 /engine/media 的 QuizTab、VocabTab），桌面和 Android 共用。
//! 單字庫：`/knowledge/words`，搜尋、來源篩選照 VocabTab。
//! 聽力測驗：`/knowledge/listening_quiz`，出題、升降級照 useAdaptiveQuiz（12 題、A1–C1，從 A2 開始；
//! 連對 2 題升一級、答錯降一級；前 6 題先出 CEFR-J 的、之後先出 Oxford 的）。
//! 音檔 `/knowledge/listening_quiz/audio/{檔名}` 用 [`crate::audio::clip`] 拿和解（上限同 Wiki 朗讀音檔）。
//! 網頁的測驗也沒寫回後端，這裡一樣只在本機作答、對答案。

use std::collections::HashSet;

use serde::Deserialize;

use crate::api::{lenient_vec, ApiError, Client, Result};
use crate::audio::{self, Clip};

/// 測驗的等級（同網頁 LEVEL_ORDER）
pub const LEVELS: [&str; 5] = ["a1", "a2", "b1", "b2", "c1"];
/// 一次測幾題（同網頁 MAX_TEST_QUESTIONS）
pub const MAX_QUESTIONS: usize = 12;
/// 測驗音檔的路徑開頭（後端 audio_url 就是這個加檔名）
pub const QUIZ_AUDIO: &str = "/knowledge/listening_quiz/audio/";

/// 單字庫的一個字（後端 WordResponse）
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct VocabWord {
    pub word: String,
    #[serde(default)]
    pub part_of_speech: String,
    #[serde(default)]
    pub cefr_level: String,
    #[serde(default)]
    pub source: String,
    /// 最前面一兩個意思；字典沒有、舊的後端是 None
    #[serde(default, deserialize_with = "crate::words::opt_plain")]
    pub zh: Option<String>,
    #[serde(default)]
    pub ipa: Option<String>,
}

/// 聽力測驗的一題（後端 ListeningQuizItemResponse）
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct QuizItem {
    pub id: i64,
    pub word: String,
    #[serde(default)]
    pub cefr_level: String,
    #[serde(default)]
    pub part_of_speech: Option<String>,
    #[serde(default)]
    pub sentence: String,
    #[serde(default)]
    pub question: String,
    #[serde(default)]
    pub options: Vec<String>,
    pub correct_option: i64,
    #[serde(default)]
    pub audio_url: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
}

impl Client {
    /// 字表全部，帶中文（同網頁：limit 20000，後端最多也只給這麼多）。存一份在這台，斷網點字也有意思可看；
    /// 兩萬字帶中文有 2.7 MB，再拿時先問有沒有變
    pub fn vocab_words(&self) -> Result<Vec<VocabWord>> {
        let q = [("limit", "20000".into()), ("fields", "zh".into())];
        self.get_tagged("/knowledge/words", &q)
    }

    /// 聽力測驗全部題目；讀不懂的那題跳過
    pub fn listening_quiz(&self) -> Result<Vec<QuizItem>> {
        Ok(lenient_vec(
            self.get_json("/knowledge/listening_quiz", &[])?,
        ))
    }

    /// 一題的音檔 → （取樣率, 單聲道 s16le）。背景執行緒叫
    pub fn quiz_audio(&self, audio_url: &str) -> Result<(u32, Vec<u8>)> {
        let f = quiz_file(audio_url)
            .ok_or_else(|| ApiError::Parse(format!("音檔名不對：{audio_url}")))?;
        let c = Clip {
            path: format!("{QUIZ_AUDIO}{f}"),
            from: 0.0,
            to: None,
        };
        audio::clip(self, &c)
    }
}

/// 後端的 audio_url（或只有檔名）→ 編碼好的檔名；同網頁只用檔名，有 `/`、`\`、`..`、控制字元的不收
pub fn quiz_file(audio_url: &str) -> Option<String> {
    let f = audio_url.strip_prefix(QUIZ_AUDIO).unwrap_or(audio_url);
    if f.contains(['/', '\\']) || f.contains("..") || f.chars().any(char::is_control) {
        return None;
    }
    crate::media::seg(f).ok()
}

/// 單字庫的來源（排好、不重複；同網頁下拉選單）
pub fn vocab_sources(words: &[VocabWord]) -> Vec<String> {
    let mut s: Vec<String> = words
        .iter()
        .filter(|w| !w.source.is_empty())
        .map(|w| w.source.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    s.sort();
    s
}

/// 來源給人看的名字；後端記的是匯入時的代號。不認得的照原字
pub fn source_name(source: &str) -> &str {
    match source {
        "olp-en-cefrj" => "CEFR-J 單字表",
        "oxford-5000" => "牛津 5000",
        s => s,
    }
}

/// 詞性給人看的名字；兩份單字表的寫法不一樣（連打錯的都有）。不認得的照原字
pub fn pos_name(pos: &str) -> &str {
    match pos {
        "noun" => "名詞",
        "adjective" => "形容詞",
        "verb" | "vern" | "be-verb" | "do-verb" | "have-verb" | "linking verb" => "動詞",
        "adverb" => "副詞",
        "pronoun" => "代名詞",
        "preposition" => "介系詞",
        "determiner" => "限定詞",
        "conjunction" => "連接詞",
        "number" => "數詞",
        "ordinal number" => "序數",
        "exclamation" | "interjection" => "感嘆詞",
        "modal verb" | "modal auxiliary" => "情態助動詞",
        "auxiliary verb" => "助動詞",
        "definite article" | "indefinite article" => "冠詞",
        "infinitive marker" | "infinitive-to" => "不定詞 to",
        s => s,
    }
}

/// 照來源（None 是全部）、搜尋字篩，回留下的位置（同網頁：不分大小寫，比字、詞性、等級、來源）
pub fn vocab_filter(words: &[VocabWord], query: &str, source: Option<&str>) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    words
        .iter()
        .enumerate()
        .filter(|(_, w)| source.is_none_or(|s| w.source.eq_ignore_ascii_case(s)))
        .filter(|(_, w)| {
            q.is_empty()
                || [
                    &w.word,
                    &w.part_of_speech,
                    pos_name(&w.part_of_speech),
                    &w.cefr_level,
                    &w.source,
                    source_name(&w.source),
                ]
                .iter()
                .any(|f| f.to_lowercase().contains(&q))
        })
        .map(|(i, _)| i)
        .collect()
}

/// 作答的結果：哪一題、選第幾個、對不對
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Answer {
    pub id: i64,
    pub selected: usize,
    pub correct: bool,
}

/// 一次測驗（同網頁 useAdaptiveQuiz）。題目整份收著；`current` 是題目的位置
#[derive(Debug, Clone, Default)]
pub struct Quiz {
    items: Vec<QuizItem>,
    rng: u64,
    pub running: bool,
    current: Option<usize>,
    /// 答完這題就先選好的下一題（同網頁 pendingQuestion）
    pending: Option<usize>,
    asked: HashSet<i64>,
    /// 現在的等級（[`LEVELS`] 的位置）
    pub level: usize,
    pub streak_correct: u32,
    streak_wrong: u32,
    pub answered: usize,
    pub correct: usize,
    /// 最高到過的等級、測完的等級；`done` 有值就是測完了
    pub peak: Option<usize>,
    pub done: Option<usize>,
    pub last: Option<Answer>,
}

impl Quiz {
    pub fn new(items: Vec<QuizItem>) -> Quiz {
        Quiz {
            items,
            level: 1,
            ..Default::default()
        }
    }

    pub fn items(&self) -> &[QuizItem] {
        &self.items
    }

    pub fn current(&self) -> Option<&QuizItem> {
        self.items.get(self.current?)
    }

    /// 這題答過了（顯示句子、對答案、「下一題」）
    pub fn answered_current(&self) -> bool {
        matches!((self.current(), self.last), (Some(q), Some(a)) if q.id == a.id)
    }

    /// 開始（再測一次也是這個）；沒有題目回錯。seed 給亂數（同網頁 Math.random 抽題）
    pub fn start(&mut self, seed: u64) -> std::result::Result<(), &'static str> {
        self.rng = seed | 1;
        self.asked.clear();
        self.answered = 0;
        let first = self.pick(1).ok_or("沒有可用的聽力題目")?;
        self.asked.insert(self.items[first].id);
        *self = Quiz {
            items: std::mem::take(&mut self.items),
            rng: self.rng,
            asked: std::mem::take(&mut self.asked),
            running: true,
            current: Some(first),
            level: 1,
            ..Default::default()
        };
        Ok(())
    }

    /// 選第 `selected` 個選項；不在作答中、這題答過的不理。回對不對
    pub fn answer(&mut self, selected: usize) -> Option<bool> {
        let q = self.current().filter(|_| !self.answered_current())?;
        let (id, correct) = (q.id, selected as i64 == q.correct_option);
        self.last = Some(Answer {
            id,
            selected,
            correct,
        });
        self.peak = Some(self.peak.unwrap_or(0).max(self.level));
        let mut next = self.level;
        if correct {
            self.correct += 1;
            self.streak_correct += 1;
            self.streak_wrong = 0;
            if self.streak_correct >= 2 && self.level < LEVELS.len() - 1 {
                next = self.level + 1;
                self.streak_correct = 0;
            }
        } else {
            self.streak_wrong += 1;
            self.streak_correct = 0;
            next = self.level.saturating_sub(1);
            if self.streak_wrong >= 2 {
                self.streak_wrong = 0;
            }
        }
        self.level = next;
        // 網頁抽下一題時「答了幾題」還是舊的（決定先出哪個來源），這裡照它先抽再加
        let pick = self.pick(next);
        self.answered += 1;
        match pick.filter(|_| self.answered < MAX_QUESTIONS) {
            Some(i) => {
                self.asked.insert(self.items[i].id);
                self.pending = Some(i);
            }
            None => self.finish(next),
        }
        Some(correct)
    }

    /// 下一題（答完按「下一題」）
    pub fn next(&mut self) {
        if !self.running || self.answered >= MAX_QUESTIONS {
            return;
        }
        let next = self.pending.take().or_else(|| self.pick(self.level));
        match next {
            Some(i) => {
                self.asked.insert(self.items[i].id);
                self.current = Some(i);
                self.last = None;
            }
            None => self.finish(self.level),
        }
    }

    fn finish(&mut self, level: usize) {
        self.done = Some(level);
        self.pending = None;
        self.running = false;
        self.current = None;
    }

    /// 抽一題沒出過的：先這個等級、再往上下找，都沒有就隨便一題
    fn pick(&mut self, level: usize) -> Option<usize> {
        let unused: Vec<usize> = (0..self.items.len())
            .filter(|&i| !self.asked.contains(&self.items[i].id))
            .collect();
        if unused.is_empty() {
            return None;
        }
        let at = |l: usize| -> Vec<usize> {
            unused
                .iter()
                .copied()
                .filter(|&i| self.items[i].cefr_level.eq_ignore_ascii_case(LEVELS[l]))
                .collect()
        };
        let mut order = vec![level];
        for d in 1..LEVELS.len() {
            order.extend(level.checked_add(d).filter(|&l| l < LEVELS.len()));
            order.extend(level.checked_sub(d));
        }
        let pool = order
            .into_iter()
            .filter(|&l| l < LEVELS.len())
            .map(at)
            .find(|p| !p.is_empty())
            .unwrap_or_else(|| unused.clone());
        let prefs: &[&str] = if self.answered < 6 {
            &["olp-en-cefrj", "cefrj", "cefr"]
        } else {
            &["oxford-5000", "oxford"]
        };
        let pool = prefs
            .iter()
            .map(|p| {
                pool.iter()
                    .copied()
                    .filter(|&i| {
                        let s = self.items[i].source.as_deref().unwrap_or("");
                        s.to_lowercase().contains(p)
                    })
                    .collect::<Vec<_>>()
            })
            .find(|s| !s.is_empty())
            .unwrap_or(pool);
        Some(pool[self.rand(pool.len())])
    }

    /// xorshift64：抽題用，不用加套件
    fn rand(&mut self, n: usize) -> usize {
        let mut x = self.rng.max(1);
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        (x % n as u64) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: i64, level: &str, source: &str) -> QuizItem {
        QuizItem {
            id,
            word: format!("w{id}"),
            cefr_level: level.into(),
            part_of_speech: None,
            sentence: "s".into(),
            question: "q".into(),
            options: vec!["a".into(), "b".into(), "c".into()],
            correct_option: 1,
            audio_url: None,
            source: Some(source.into()),
        }
    }

    #[test]
    fn 格式_後端兩支的回應讀得懂_壞的那題跳過() {
        let w: Vec<VocabWord> = serde_json::from_str(
            r#"[{"word":"go","part_of_speech":"verb","cefr_level":"a1","source":"oxford-3000"}]"#,
        )
        .unwrap();
        assert_eq!(w[0].source, "oxford-3000");
        let v: serde_json::Value = serde_json::from_str(
            r#"[{"id":3,"word":"bank","cefr_level":"b1","part_of_speech":null,"sentence":"I went to the bank.",
                "question":"Where?","options":["bank","bang"],"correct_option":0,
                "pronunciation_distractor_index":1,"audio_url":"/knowledge/listening_quiz/audio/q3.mp3","source":null},
               {"id":"壞的"}]"#,
        )
        .unwrap();
        let q: Vec<QuizItem> = lenient_vec(v);
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].options, ["bank", "bang"]);
        assert_eq!(
            q[0].audio_url.as_deref(),
            Some("/knowledge/listening_quiz/audio/q3.mp3")
        );
    }

    #[test]
    fn 音檔名_只收檔名_要編碼_擋斜線和兩點() {
        assert_eq!(
            quiz_file("/knowledge/listening_quiz/audio/q 3.mp3").as_deref(),
            Some("q%203.mp3")
        );
        assert_eq!(quiz_file("q3.mp3").as_deref(), Some("q3.mp3"));
        for bad in [
            "",
            "..",
            ".",
            "/knowledge/listening_quiz/audio/",
            "/knowledge/listening_quiz/audio/../x.mp3",
            "/knowledge/listening_quiz/audio/a/b.mp3",
            "/static/q3.mp3",
            "https://e.com/q3.mp3",
            "a\\b.mp3",
            "a\n.mp3",
            "..mp3",
        ] {
            assert_eq!(quiz_file(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn 單字庫_來源不重複排好_搜尋不分大小寫比四欄() {
        let w = |word: &str, pos: &str, lv: &str, src: &str| VocabWord {
            word: word.into(),
            part_of_speech: pos.into(),
            cefr_level: lv.into(),
            source: src.into(),
            zh: None,
            ipa: None,
        };
        let all = [
            w("Apple", "noun", "a1", "oxford"),
            w("run", "verb", "a1", "cefrj"),
            w("abate", "verb", "c1", "oxford"),
            w("x", "noun", "b1", ""),
        ];
        assert_eq!(vocab_sources(&all), ["cefrj", "oxford"]);
        assert_eq!(vocab_filter(&all, "", None).len(), 4);
        assert_eq!(vocab_filter(&all, " apple ", None), [0]);
        assert_eq!(vocab_filter(&all, "VERB", None).len(), 2);
        assert_eq!(vocab_filter(&all, "verb", Some("OXFORD")), [2]);
        assert_eq!(vocab_filter(&all, "c1", None).len(), 1);
        let all = [w("run", "verb", "a1", "oxford-5000")];
        assert_eq!(
            vocab_filter(&all, "牛津", None),
            [0],
            "照畫面上的名字也找得到"
        );
        assert_eq!(vocab_filter(&all, "動詞", None), [0]);
        assert_eq!((pos_name("noun"), pos_name("別的")), ("名詞", "別的"));
        assert_eq!(
            vocab_filter(&all, "", Some("oxford-5000")),
            [0],
            "篩來源照舊用代號"
        );
        assert_eq!(source_name("別的"), "別的");
    }

    #[test]
    fn 測驗_從a2開始_連對兩題升級_答錯降級_對答案() {
        let items: Vec<QuizItem> = (0..40)
            .map(|i| item(i, LEVELS[i as usize % 5], "oxford"))
            .collect();
        let mut q = Quiz::new(items);
        assert!(!q.running);
        q.start(7).unwrap();
        assert_eq!(q.current().unwrap().cefr_level, "a2");
        assert!(!q.answered_current());
        assert_eq!(q.answer(1), Some(true));
        assert!(q.answered_current());
        assert_eq!(q.answer(0), None, "答過的不再算");
        assert_eq!((q.level, q.streak_correct), (1, 1));
        q.next();
        assert!(!q.answered_current());
        assert_eq!(q.answer(1), Some(true));
        assert_eq!((q.level, q.streak_correct), (2, 0), "連對兩題升 B1");
        q.next();
        assert_eq!(q.current().unwrap().cefr_level, "b1");
        assert_eq!(q.last, None);
        assert_eq!(q.answer(2), Some(false));
        assert_eq!(q.last.unwrap().selected, 2);
        assert_eq!(q.level, 1, "答錯降一級");
        assert_eq!((q.answered, q.correct, q.peak), (3, 2, Some(2)));
    }

    #[test]
    fn 測驗_十二題就結束_題目不重複_沒題目回錯() {
        let items: Vec<QuizItem> = (0..30).map(|i| item(i, "b1", "cefrj")).collect();
        let mut q = Quiz::new(items);
        q.start(1).unwrap();
        let mut seen = HashSet::new();
        while q.running {
            assert!(seen.insert(q.current().unwrap().id), "出過的題又出");
            q.answer(1);
            q.next();
        }
        assert_eq!((q.answered, q.correct), (MAX_QUESTIONS, MAX_QUESTIONS));
        assert_eq!(q.done, Some(4), "全對一路升到 C1");
        assert!(q.current().is_none());
        // 再測一次：從頭來
        q.start(2).unwrap();
        assert_eq!((q.answered, q.done, q.level), (0, None, 1));

        // 題目比 12 題少：出完就結束
        let mut q = Quiz::new((0..3).map(|i| item(i, "a1", "x")).collect());
        q.start(3).unwrap();
        for _ in 0..3 {
            q.answer(0);
            q.next();
        }
        assert_eq!((q.answered, q.done), (3, Some(0)));
        assert!(Quiz::new(Vec::new()).start(1).is_err());
    }

    #[test]
    fn 測驗_前六題先出_cefrj_之後先出_oxford() {
        let mut items: Vec<QuizItem> = (0..20).map(|i| item(i, "a2", "olp-en-cefrj")).collect();
        items.extend((20..40).map(|i| item(i, "a2", "Oxford-5000")));
        let mut q = Quiz::new(items);
        q.start(9).unwrap();
        let mut ids = Vec::new();
        for _ in 0..8 {
            ids.push(q.current().unwrap().id);
            q.answer(0); // 一直錯，等級停在 A1／A2 找得到的
            q.next();
        }
        assert!(ids[..7].iter().all(|&i| i < 20), "{ids:?}");
        assert!(ids[7] >= 20, "{ids:?}");
    }
}
