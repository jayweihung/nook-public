//! 單字庫（#1276，Android）：字幕小卡、我的單字、複習。存了什麼、還沒送的、複習到哪在 nook_core::words，
//! 畫面上的字在 nook_core::words::say，都跟桌面同一份；這裡把它們組成 Kotlin 直接畫的樣子。
//! [`see`]、[`act`]、[`hits`] 不連網，UI 執行緒叫；[`net`] 會連網，Kotlin 在背景叫。

use std::collections::HashSet;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use jni::objects::{JClass, JIntArray, JString};
use jni::sys::{jbyteArray, jint, jintArray, jlong, jstring};
use jni::JNIEnv;
use nook_core::api::{ApiError, Client};
use nook_core::media::{Cue, Illustration};
use nook_core::wiki_read::Grade;
use nook_core::words::store::{Synced, View, Words};
use nook_core::words::text::{spot, Pick, Spot};
use nook_core::words::{
    say, sound, Ask, Draft, Item, Line, Lookup, NewLine, Said, Sense, Song, WordCard, NOTE, SONG_BY,
};
use serde_json::{json, Value};

use crate::media::u16_at;
use crate::{api, api_err, call, fail, guard, lock, media, string, study, text, CACHE};

/// 比平常久就說一聲
const SLOW: Duration = Duration::from_secs(8);
/// 後端的字典還在準備：最多再問幾次（Kotlin 每 8 秒問一次）
const TRIES: u32 = 20;
/// 小卡裡左右各露出幾個旁邊的字
const NEAR: usize = 3;

/// 上一次沒連上的原因
static ERR: Mutex<Option<String>> = Mutex::new(None);
/// 「再來 10 張」沒有牌了
static NO_MORE: AtomicBool = AtomicBool::new(false);
static CARD: Mutex<Option<Card>> = Mutex::new(None);

/// 小卡從哪裡來的
#[derive(Clone)]
enum Src {
    /// 影音的第 `i` 句
    Cue {
        i: usize,
        vid: String,
        cue: Cue,
        zh: Option<String>,
    },
    /// Natasha 的回答、單字庫的例句裡點的
    Said { spot: Spot, said: Said },
    /// 字表的一個字（沒有句子）
    Word,
}

enum Look {
    Wait(Instant),
    Ok,
    /// 字典還在準備；問過幾次
    Soon(u32),
    /// 沒查到：為什麼
    Miss(String),
}

struct Card {
    src: Src,
    /// 選了那句的哪幾個字
    pick: Option<Pick>,
    text: String,
    /// 查到的幾種（單字、片語），第一個是建議存的
    looks: Vec<Lookup>,
    sel: usize,
    picked: HashSet<usize>,
    look: Look,
    /// 第幾次查：慢回來的舊的不放
    n: i64,
}

fn book() -> Option<&'static Words> {
    Some(CACHE.get()?.words())
}

fn view() -> std::sync::Arc<View> {
    match (api(), book()) {
        (Ok(_), Some(w)) => w.view(),
        _ => Default::default(),
    }
}

/// 登入了（或同一把再設一次）：這台記的是別人的就整份清掉
pub fn bind(api: &Client) {
    if let Some(w) = book() {
        w.bind(api);
    }
}

/// 登出、過期、換帳號：畫面上的收掉（本機的檔由 nook_core 一起清）
pub fn forget() {
    *lock(&CARD) = None;
    *lock(&ERR) = None;
    NO_MORE.store(false, Ordering::Relaxed);
}

/// 存著的字有幾筆沒送；設定頁登出那列用
fn held() -> Option<String> {
    say::held(&view())
}

// ---- 小卡 ----

impl Src {
    fn line(&self, pick: Option<&Pick>) -> Option<NewLine> {
        match (self, pick?) {
            (Src::Cue { vid, cue, zh, .. }, p) => Some(NewLine::cue(vid, cue, zh.as_deref(), p)),
            (Src::Said { spot, said }, p) => NewLine::said(said, spot, p),
            (Src::Word, _) => None,
        }
    }

    /// 選字用的那段；字表來的是空的
    fn said(&self) -> &str {
        match self {
            Src::Cue { cue, .. } => &cue.text,
            Src::Said { spot, .. } => &spot.text,
            Src::Word => "",
        }
    }

    /// 完整的一句（查字、問 Natasha 時一起給）
    fn sentence(&self) -> Option<&str> {
        match self {
            Src::Cue { cue, .. } => Some(&cue.text),
            Src::Said { spot, .. } => spot.whole.then_some(&*spot.text),
            Src::Word => None,
        }
    }
}

/// 這個字現在知道的：我的單字、字表
fn here(text: &str) -> Lookup {
    study::with_words(|dict| Lookup::here(text, &view().items, dict))
}

impl Card {
    fn new(src: Src, pick: Option<Pick>, text: String) -> Card {
        let mut c = Card {
            src,
            pick,
            text,
            looks: Vec::new(),
            sel: 0,
            picked: HashSet::new(),
            look: Look::Ok,
            n: 0,
        };
        c.ask();
        c
    }

    /// 換了字：先放這台知道的，等 Kotlin 去查
    fn ask(&mut self) {
        static N: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
        self.looks = vec![here(&self.text)];
        self.choose(0);
        self.look = Look::Wait(Instant::now());
        self.n = N.fetch_add(1, Ordering::Relaxed) + 1;
    }

    /// 換成查到的第 `k` 種（單字 ⇄ 片語）；句子裡標的範圍跟著換，存過的字先勾好現在用的意思
    fn choose(&mut self, k: usize) {
        let Some(l) = self.looks.get(k) else { return };
        if let Some(p) = l.range.and_then(|r| Pick::at_chars(self.src.said(), r)) {
            self.pick = Some(p);
        }
        self.sel = k;
        self.picked = (view().has(&l.word)).map_or_else(HashSet::new, |i| i.using(&l.senses));
    }

    fn turn(&mut self, f: impl FnOnce(&Pick, &str) -> Pick) {
        let Some(p) = &self.pick else { return };
        let new = f(p, self.src.said());
        if new != *p {
            self.text = new.text(self.src.said());
            self.pick = Some(new);
            self.ask();
        }
    }

    /// 查回來了；字典還在準備、要再問的回 true
    fn got(&mut self, got: Result<nook_core::words::store::Look, ApiError>) -> bool {
        match got {
            Ok(v) if v.soon => {
                let tries = match self.look {
                    Look::Soon(k) => k + 1,
                    _ => 1,
                };
                // 這台存的字表有意思就先留著，不拿空的蓋掉
                if tries == 1 && self.looks.iter().all(|l| l.senses.is_empty()) {
                    self.looks = v.words;
                    self.choose(0);
                }
                if tries >= TRIES {
                    self.look = Look::Miss(say::NOT_SOON.into());
                    return false;
                }
                self.look = Look::Soon(tries);
                return true;
            }
            Ok(v) => {
                // 等字典時點過別種（單字、片語）的，不換掉
                let k = match self.look {
                    Look::Soon(_) if self.sel < v.words.len() => self.sel,
                    _ => 0,
                };
                self.looks = v.words;
                self.look = Look::Ok;
                self.choose(k);
            }
            Err(e) => self.look = Look::Miss(say::miss(&e).into()),
        }
        false
    }

    /// 這個字連這一句都存過了
    fn saved(&self, v: &View) -> bool {
        let at = self.src.line(self.pick.as_ref());
        (self.looks.get(self.sel).and_then(|l| v.has(&l.word)))
            .is_some_and(|i| i.has_line(at.as_ref()))
    }

    /// 要存的那筆；這句存過、又沒改意思是 None
    fn draft(&self, zh: &str) -> Option<Draft> {
        let look = self.looks.get(self.sel)?.clone();
        let line = self.src.line(self.pick.as_ref());
        let text = if self.sel == 0 {
            &self.text
        } else {
            &look.word
        }
        .clone();
        let (v, sure) = (view(), matches!(self.look, Look::Ok));
        let mine = v.has(&look.word);
        Draft::card(look, mine, &self.picked, zh, line, sure, &text)
    }

    /// `{"n":第幾次查,"i":第幾句|null,"range":選了哪段（UTF-16）|null,"from":那句開頭 ms,"to":句尾 ms,"wait":還在查,"word","about","sound",
    /// "near":[[第幾個字,字,選了]]|null,"left","right":那邊還有字,"kinds":[查到的幾種],"sel",
    /// "note":為什麼還沒有意思|null,"bones":畫成在載入,"senses":[[`senses`]],"had":已在單字庫哪天再考|null,"take":拿掉那顆|null,"id":存過的那張|null,"now":意思列裡看不出來時寫現在的意思|null,"hint":自己寫那格的提示,
    /// "save":鈕上的字（沒有東西要存是 null）,"ask":請 Natasha 講的話}`，
    /// 存過的字多 `"others":[別的句子]` 和 [`extras`]；
    /// `own` 是他自己寫的意思
    fn json(&self, own: &str) -> Value {
        let v = view();
        let Some(l) = self.looks.get(self.sel) else {
            return Value::Null;
        };
        let item = v.has(&l.word);
        let bare = l.senses.is_empty();
        let slow = matches!(self.look, Look::Wait(t) if t.elapsed() >= SLOW);
        let note = match &self.look {
            Look::Miss(why) => Some(why.as_str()),
            Look::Wait(_) if bare && slow => Some(say::SLOW),
            Look::Soon(_) if bare => Some(say::SOON),
            Look::Ok if bare => Some(say::NO_SENSE),
            _ => None,
        };
        let mean = item.map_or(!own.trim().is_empty() || !self.picked.is_empty(), |i| {
            i.changed(&l.senses, &self.picked, own)
        });
        let said = self.src.said();
        let mut j = json!({
            "n": self.n, "wait": matches!(self.look, Look::Wait(_) | Look::Soon(_)),
            "word": l.word, "about": l.about(), "sound": sound(&l.word),
            "kinds": self.looks.iter().map(|l| &l.word).collect::<Vec<_>>(), "sel": self.sel,
            "note": note, "bones": bare && !slow && matches!(self.look, Look::Wait(_)),
            "senses": senses(&l.senses, &self.picked),
            "had": item.map(Item::had), "take": item.map(|_| say::TAKE), "id": item.map(|i| i.id),
            "now": item.and_then(|i| i.now(&l.senses)), "hint": if item.is_some() { say::REWRITE } else { say::WRITE },
            "save": say::save_label(item.is_some(), self.saved(&v), mean),
            "ask": say::ask(&self.text, self.src.sentence()),
        });
        // 存過的字：圖和別的句子（正在看的那句不再列）
        if let Some(i) = item {
            let at = self.src.line(self.pick.as_ref());
            j["others"] = i.others(at.as_ref()).iter().map(line).collect();
            extras(&mut j, i);
        }
        if let (Src::Cue { i, cue, .. }, Some(p)) = (&self.src, &self.pick) {
            j["i"] = json!(i);
            j["range"] = span(said, &p.range());
            (j["from"], j["to"]) = (json!(cue.start_ms), json!(cue.end_ms()));
        }
        if let Some(p) = &self.pick {
            let all: Vec<_> = p.words().collect();
            let a = all.iter().position(|w| w.1).unwrap_or(0);
            let b = all.iter().rposition(|w| w.1).unwrap_or(0);
            let (from, to) = (a.saturating_sub(NEAR), (b + NEAR + 1).min(all.len()));
            j["near"] = (from..to)
                .map(|k| json!([k, said[all[k].0.clone()], all[k].1]))
                .collect();
            (j["left"], j["right"]) = (json!(from > 0), json!(to < all.len()));
        }
        j
    }
}

/// 位元組範圍 → Kotlin 字串的位置
fn span(s: &str, r: &Range<usize>) -> Value {
    json!([u16_at(s, r.start), u16_at(s, r.end)])
}

/// Kotlin 字串的第 `at` 個 → 位元組；超過結尾是 None
fn byte_at(s: &str, at: usize) -> Option<usize> {
    let mut n = 0;
    s.char_indices().find_map(|(b, c)| {
        n += c.len_utf16();
        (n > at).then_some(b)
    })
}

/// `[{"tag":領域|null,"say","label","on"}]`
fn senses(list: &[Sense], picked: &HashSet<usize>) -> Value {
    (list.iter().enumerate())
        .map(|(k, s)| json!({ "tag": s.tag(), "say": s.say(), "label": s.label(), "on": picked.contains(&k) }))
        .collect()
}

/// 存進這台：`{"toast","undo":復原用的編號|null}`
fn put(mut d: Draft) -> Value {
    let (Ok(a), Some(w)) = (api(), book()) else {
        return json!({});
    };
    if let (Some(l), None) = (&d.body.line, &d.title) {
        if let Some(v) = &l.video_id {
            (d.title, d.audio_url) = media::from_of(v);
        }
    }
    let word = d.body.word.clone();
    let mean = d.body.zh.is_some() || !d.body.sense_ids.is_empty();
    match w.save(&a, d) {
        Some(got) => {
            let (toast, undo) = say::stored(&word, got, mean);
            json!({ "toast": toast, "undo": undo })
        }
        None => json!({}),
    }
}

// ---- 畫面 ----

fn line(l: &Line) -> Value {
    let to = l.video_id.as_ref().map(|v| (v, l.start_ms));
    // 簽好的網址換成完整的；放不了的（外站不是 https）當沒有聲音
    let clip = l
        .clip()
        .and_then(|(u, a, b)| Some(json!([api().ok()?.media_url(u)?, a, b])));
    json!({
        "text": l.text, "at": l.at().map(|r| span(&l.text, &r)), "zh": l.zh, "place": l.place(), "source": l.source(),
        "vid": to.map(|t| t.0), "ms": to.and_then(|t| t.1), "clip": clip, "play": l.play_label(), "said": l.said(),
    })
}

/// 單字歌：跟 [`line`] 一樣給播放用的，多 `"about","lyrics":[[英文,中文|null]],"credit":{"text","url"}`
fn song(s: &Song) -> Value {
    let mut j = line(&s.line());
    let c = s.credit.as_ref();
    j["place"] = json!(c.map(|c| &c.text));
    j["about"] = json!(s.about());
    j["lyrics"] = (s.lines.iter().filter(|l| !l.en.is_empty()))
        .map(|l| json!([l.en, l.zh]))
        .collect();
    j["credit"] = json!(c);
    // 歌詞是一行一行唱的，不當例句存，只存那個字
    j["said"] = json!(Said {
        kind: NOTE.into(),
        ..Said::default()
    });
    j
}

fn means(v: &[(Option<&str>, &str)]) -> Value {
    json!(v)
}

/// 改意思要的：`{"id","zh","own":自己寫的,"senses"}`
fn edit(i: &Item) -> Value {
    json!({ "id": i.id, "zh": i.zh, "own": i.own(), "senses": senses(&i.senses, &HashSet::new()) })
}

/// 圖的名字：換了圖就換一個，畫面照它來拿（[`figure`]）
fn pic_key(i: &Illustration) -> i64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    (&i.svg, &i.image).hash(&mut h);
    (h.finish() >> 1) as i64
}

/// 加上圖和還在做的：`"pic":{"key","what":圖說|null,"paint":墊白底}|null,"draw":圖還在畫的那行|null,"write":例句還在寫的那行|null,"busy":隔幾個 20 秒再拿一次清單（0 是都做好了）`
fn extras(j: &mut Value, i: &Item) {
    j["pic"] = (i.illustration.as_ref()).map_or(
        Value::Null,
        |p| json!({ "key": pic_key(p), "what": p.cap(), "paint": true }),
    );
    j["draw"] = json!(i.drawing().then_some(say::DRAWING));
    j["write"] = json!(i.writing().then_some(say::WRITING));
    let every = (1..=60).find(|n| i.again(*n));
    j["busy"] = json!(every.unwrap_or(0));
}

/// 單字的圖 key（[`pic_key`]）：svg 等比放進 w×h 像素，畫好的點陣圖原樣給（會連網，不要在 UI 執行緒叫）。
/// 沒有這張（字刪了、換了一張）、畫不出來是空的，這次拿不到是 None（下次再拿）
fn figure(key: i64, w: u32, h: u32) -> Option<Vec<u8>> {
    let v = view();
    let cards = v.session.iter().flat_map(|s| &s.cards);
    let all = (v.items.iter()).chain(cards.filter_map(|c| c.word.as_ref()));
    let Some(ill) = (all.filter_map(|i| i.illustration.as_ref())).find(|i| pic_key(i) == key)
    else {
        return Some(vec![]);
    };
    if let Some(svg) = &ill.svg {
        // 壞的圖讓 resvg panic 時當成畫不出來（同黑板的圖）
        let png = std::panic::catch_unwind(|| crate::lesson::raster(svg, w, h));
        return Some(png.ok().flatten().unwrap_or_default());
    }
    api().ok()?.lesson_paint(ill.image.as_ref()?).ok()
}

fn item(i: &Item) -> Value {
    let mut j = json!({
        "id": i.id, "word": i.word, "about": i.about(), "sound": i.sound(), "means": means(&i.means()), "edit": edit(i),
        "lines": i.lines.iter().map(line).collect::<Vec<_>>(),
        "examples": i.more().iter().map(line).collect::<Vec<_>>(),
        "next": i.next_line(), "off": i.retired(), "sent": i.id > 0, "song": i.song.as_ref().map(song),
    });
    extras(&mut j, i);
    j
}

fn page(v: &View, q: &str) -> Value {
    let q = q.trim().to_lowercase();
    let today = (!v.items.is_empty() || v.left() > 0).then(|| {
        let (title, hint, go) = say::headline(v);
        json!({ "title": title, "hint": hint, "go": go })
    });
    let rows = v.items.iter().filter(|i| say::hits(i, &q)).map(|i| {
        json!({
            "id": i.id, "word": i.word, "means": means(&i.means()), "from": i.lines.first().map(|l| &l.text),
            "lines": i.lines.len(), "when": i.when(), "off": i.retired(),
        })
    });
    let err = lock(&ERR).clone();
    json!({
        "known": v.known, "n": v.items.len(), "today": today, "rows": rows.collect::<Vec<_>>(),
        "note": say::note(v, err.as_deref()), "err": err, "held": say::held(v), "no_more": NO_MORE.load(Ordering::Relaxed),
        "try": say::TRY,
    })
}

/// 複習中的那張；還沒翻面的不帶答案（畫面、報讀、記錄都拿不到）
fn card(c: &WordCard, shown: bool) -> Value {
    let ask = match c.ask() {
        Ask::Meaning => "meaning",
        Ask::Cloze => "cloze",
        Ask::Listen => "listen",
    };
    let base = json!({ "key": c.key, "head": c.head(), "prompt": c.prompt(), "ask": ask });
    let more = match (shown, c.ask(), c.line()) {
        (false, Ask::Cloze, Some(l)) => json!({ "cloze": say::cloze(l), "zh": l.zh }),
        (false, Ask::Listen, l) => {
            // 句子要按了才看；要考的字不標
            let mut l = l.map_or(Value::Null, line);
            l["at"] = Value::Null;
            json!({ "line": l })
        }
        (false, ..) => {
            let l = c
                .line()
                .map(|l| json!({ "text": l.text, "at": l.at().map(|r| span(&l.text, &r)) }));
            json!({ "heading": c.heading, "line": l })
        }
        _ => json!({
            "heading": c.heading, "lines": c.backs().iter().map(line).collect::<Vec<_>>(), "about": c.word.as_ref().map(Item::about), "sound": c.sound(),
            "means": means(&c.means()), "edit": c.word.as_ref().map(edit), "unpicked": c.unpicked(), "stuck": c.stuck().then_some(say::STUCK),
            "retire": c.can_retire().then(|| Grade::Retire.label()),
            "grades": Grade::ALL.map(|g| json!([grade_id(g), g.label(), c.next(g)])),
        }),
    };
    let (Value::Object(mut b), Value::Object(m)) = (base, more) else {
        unreachable!("兩個都是上面寫的物件");
    };
    b.extend(m);
    let mut j = Value::Object(b);
    if let (true, Some(i)) = (shown, &c.word) {
        extras(&mut j, i);
    }
    j
}

fn grade_id(g: Grade) -> &'static str {
    match g {
        Grade::Again => "again",
        Grade::Hard => "hard",
        Grade::Good => "good",
        Grade::Retire => "retire",
    }
}

fn grade_of(id: &str) -> Option<Grade> {
    [Grade::Again, Grade::Hard, Grade::Good, Grade::Retire]
        .into_iter()
        .find(|g| grade_id(*g) == id)
}

fn review(v: &View) -> Value {
    let Some(s) = &v.session else {
        return json!({ "open": false });
    };
    let err = lock(&ERR).clone();
    let none = NO_MORE.load(Ordering::Relaxed);
    let wait = (err.as_ref()).zip(say::held(v));
    json!({
        "open": s.open, "done": s.done, "left": s.cards.len(), "shown": s.shown, "undo": s.can_undo(),
        "card": s.card().map(|c| card(c, s.shown)), "none": say::no_cards(s.done, none), "no_more": none,
        "err": say::no_deck(s, err.as_deref()), "wait": wait.map(|(e, h)| format!("{h}（{e}）。照樣可以複習，都記在這台，會自己再送")),
    })
}

/// 畫面現在的樣子（不連網、很快）。`what`：page（`q` 是搜尋的字）、item（`id`）、review、card（`q` 是他寫的意思）、brief、seen
pub fn see(what: &str, id: i64, q: &str) -> Value {
    let v = view();
    match what {
        "page" => page(&v, q),
        "item" => v.item(id).map_or(Value::Null, item),
        "review" => review(&v),
        "card" => (lock(&CARD).as_ref()).map_or(Value::Null, |c| c.json(q)),
        // 開著的那集有哪些存過的字，`id` 是現在第幾句（-1 還沒開始）：`[[字,出現在幾句,意思,下一次在第幾毫秒],…]`
        "episode" => (media::saved_in(&v.words, usize::try_from(id).ok()).into_iter())
            .filter_map(|(w, n, ms)| v.item(w).map(|w| json!([w.word, n, w.zh, ms])))
            .collect(),
        "song-by" => json!({ "text": SONG_BY.0, "url": SONG_BY.1 }),
        "seen" => json!(v.seen().into_iter().take(50).collect::<Vec<_>>()),
        // 每次畫面重排都問：分頁上的張數、在不在複習、還有沒有沒送的
        _ => json!({
            "rev": v.rev, "left": v.left(), "waiting": v.waiting, "held": held(), "err": *lock(&ERR),
            "open": v.session.as_ref().is_some_and(|s| s.open), "known": v.known,
        }),
    }
}

/// 字幕第幾句的幾個字存過了：`[從,到,從,到…]`（UTF-16）
pub fn hits(s: &str) -> Vec<i32> {
    (view().words.hits(s).into_iter())
        .flat_map(|(r, _)| [u16_at(s, r.start) as i32, u16_at(s, r.end) as i32])
        .collect()
}

// ---- 動作 ----

/// 點了第 `i` 句的第 `at` 個字元：是正在播的那句（或小卡已經指著的那句）、一般模式、不是廣告、點在字上，才出小卡
fn open(op: &Value) -> Value {
    let no = || json!({ "card": false });
    let n = |k: &str| op[k].as_i64().unwrap_or(-1);
    let mut g = lock(&CARD);
    let same = |c: &Card| matches!(&c.src, Src::Cue { i, .. } if *i as i64 == n("i"));
    if n("mode") != 0
        || op["lesson"] == true
        || !(n("cur") == n("i") || g.as_ref().is_some_and(same))
    {
        return no();
    }
    let i = usize::try_from(n("i")).ok();
    let Some((i, (vid, cue, zh))) = i.and_then(|i| Some((i, media::cue_of(i)?))) else {
        return no();
    };
    // 手指沒那麼準：點在字和字中間算旁邊的
    let near = [n("at"), n("at") - 1, n("at") + 1].into_iter();
    let hit = (near.filter_map(|a| usize::try_from(a).ok()))
        .filter_map(|a| byte_at(&cue.text, a))
        .find_map(|b| Pick::at(&cue.text, b));
    let Some(p) = hit else { return no() };
    // 再點一次同一個字：同一張，不重查
    if !g
        .as_ref()
        .is_some_and(|c| same(c) && c.pick.as_ref() == Some(&p))
    {
        let text = p.text(&cue.text);
        *g = Some(Card::new(Src::Cue { i, vid, cue, zh }, Some(p), text));
    }
    json!({ "card": true })
}

/// 點了她的回答、單字庫例句（`text`）的第 `at` 個字元：點在英文字上才出小卡。`said` 是那段字從哪來（[`Said`]）
fn said(op: &Value) -> Value {
    let s = op["text"].as_str().unwrap_or("");
    let n = op["at"].as_i64().unwrap_or(-1);
    // 手指沒那麼準：點在字和字中間算旁邊的
    let near = [n, n - 1, n + 1].into_iter();
    let hit = (near.filter_map(|a| usize::try_from(a).ok()))
        .filter_map(|a| byte_at(s, a))
        .find_map(|b| spot(s, b));
    let Some(spot) = hit else {
        return json!({ "card": false });
    };
    let said = serde_json::from_value(op["said"].clone()).unwrap_or_default();
    let (p, text) = (spot.pick.clone(), spot.pick.text(&spot.text));
    *lock(&CARD) = Some(Card::new(Src::Said { spot, said }, Some(p), text));
    json!({ "card": true })
}

/// 改這台的（不連網）。`{"toast","undo"}`、`{"card":有沒有小卡}` 或 `{}`；改完 Kotlin 叫 [`net`] 的 push 去送
pub fn act(op: &Value) -> Value {
    let s = |k: &str| op[k].as_str().unwrap_or("");
    let n = |k: &str| op[k].as_i64().unwrap_or(-1);
    let k = usize::try_from(n("k")).unwrap_or(usize::MAX);
    let on_card = |f: &mut dyn FnMut(&mut Card)| {
        if let Some(c) = lock(&CARD).as_mut() {
            f(c);
        }
        json!({})
    };
    match s("do") {
        "open" => return open(op),
        "said" => return said(op),
        "explain" => return json!({ "ask": say::explain(s("text")) }),
        "word" => {
            let c = Card::new(Src::Word, None, s("w").to_owned());
            *lock(&CARD) = Some(c);
            return json!({ "card": true });
        }
        "step" => return on_card(&mut |c| c.turn(|p, _| p.step(n("by") as i32))),
        "tap" => return on_card(&mut |c| c.turn(|p, line| p.tap(line, k))),
        "kind" => return on_card(&mut |c| c.choose(k)),
        "sense" => {
            return on_card(&mut |c| {
                if !c.picked.remove(&k) {
                    c.picked.insert(k);
                }
            })
        }
        "close" => {
            *lock(&CARD) = None;
            return json!({});
        }
        "save" => {
            let d = lock(&CARD).take().and_then(|c| c.draft(s("zh")));
            return d.map_or_else(|| json!({}), put);
        }
        "add" => return put(Draft::unsure(s("w"), here(s("w")), "", None)),
        "term" => {
            return media::term_of(k).map_or_else(|| json!({}), |(v, t)| put(Draft::lesson(&v, &t)))
        }
        _ => {}
    }
    let (Ok(a), Some(w)) = (api(), book()) else {
        return json!({});
    };
    let id = n("id");
    match s("do") {
        "unsave" => {
            let back = w.unsave(&a, s("undo"));
            return json!({ "toast": say::undone(back) });
        }
        // 整張從單字庫拿掉，可以復原
        "take" => {
            return match w.take(&a, id) {
                Some((i, undo)) => json!({ "toast": say::taken(&i), "undo": undo }),
                None => json!({}),
            }
        }
        "retire" => w.retire(&a, id, op["off"] == true),
        "mean" => {
            let on = op["picked"].as_array().into_iter().flatten();
            let on = on.filter_map(|x| Some(x.as_u64()? as usize)).collect();
            w.remean(&a, id, &on, s("zh"));
        }
        "review" => w.set_open(&a, true),
        "leave" => w.set_open(&a, false),
        "flip" => w.flip(&a),
        "grade" => {
            if let Some(g) = grade_of(s("g")) {
                w.grade(&a, g);
            }
        }
        "undo" => w.undo(&a),
        _ => return fail("不認得的動作"),
    }
    json!({})
}

// ---- 連網 ----

fn synced(a: &Client, r: Synced) -> Value {
    // 送到一半登出、換人：原因不留給下一個帳號
    if api().is_ok_and(|b| b.same_login(a)) {
        *lock(&ERR) = r.err.clone();
    }
    json!({ "login": r.login, "dropped": r.dropped.first(), "halt": r.halt, "moved": r.moved })
}

/// 連網的（背景執行緒）：push（只送）、sync（送完拿清單）、deal（送完拿今天的牌；`more` 是再多幾張）→
/// `{"login","dropped":後端不收的原因|null,"halt":沒連上，先別再試,"moved":清單變了，要再拿一次}`；
/// look（查小卡的字；`n` 是小卡那次的號碼）→ `{"again":字典還在準備，等一下再叫}`；dict（備好字表）→ `{}`；clip（重拿 `vid` 那集的聲音網址）→ `{"url"}`
pub fn net(op: &Value) -> Value {
    let a = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    let Some(w) = book() else { return json!({}) };
    match op["do"].as_str().unwrap_or("") {
        "push" => synced(&a, w.push(&a)),
        "sync" => synced(&a, w.sync(&a)),
        "deal" => {
            let more = op["more"].as_u64().map(|n| n as u32);
            NO_MORE.store(false, Ordering::Relaxed);
            let r = w.deal(&a, more);
            let none = (w.view().session.as_ref()).is_none_or(|s| s.cards.is_empty());
            NO_MORE.store(more.is_some() && !r.halt && none, Ordering::Relaxed);
            synced(&a, r)
        }
        "look" => look(&a, w, op["n"].as_i64().unwrap_or(0)),
        "dict" => {
            if study::with_words(|w| w.is_empty()) {
                study::vocab_of(&a.last());
                study::vocab_of(&a);
            }
            json!({})
        }
        "clip" => match a.media_one(op["vid"].as_str().unwrap_or("")) {
            Ok(Some(m)) => match m.audio_url.as_deref().and_then(|u| a.media_url(u)) {
                Some(u) => json!({ "url": u }),
                None => fail("那集沒有能播的音檔了"),
            },
            Ok(None) => fail("那集已經不在了"),
            Err(ApiError::Unauthorized) => api_err(ApiError::Unauthorized),
            Err(_) => fail("現在聽不到這句，連上網路再試"),
        },
        _ => fail("不認得的動作"),
    }
}

/// 查一次小卡的字，連那句、在哪一集幾秒一起給（後端靠它把這集的專業意思排前面）
fn look(a: &Client, w: &Words, n: i64) -> Value {
    let now = |g: &Option<Card>| g.as_ref().is_some_and(|c| c.n == n);
    let (text, src) = match lock(&CARD).as_ref().filter(|c| c.n == n) {
        Some(c) => (c.text.clone(), c.src.clone()),
        None => return json!({ "again": false }),
    };
    let at = match &src {
        Src::Cue { vid, cue, .. } => Some((vid.as_str(), cue.start_ms)),
        Src::Said { said, .. } => said.video_id.as_deref().zip(said.at.map(|a| a.0)),
        Src::Word => None,
    };
    let at = at.map(|(v, ms)| (v, ms.max(0)));
    let got = w.look(a, &text, src.sentence(), at);
    if matches!(got, Err(ApiError::Unauthorized)) {
        return api_err(ApiError::Unauthorized);
    }
    let mut g = lock(&CARD);
    if !now(&g) || !api().is_ok_and(|b| b.same_login(a)) {
        return json!({ "again": false });
    }
    json!({ "again": g.as_mut().is_some_and(|c| c.got(got)) })
}

// ---- JNI ----

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wordsSee<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    what: JString<'l>,
    id: jlong,
    q: JString<'l>,
) -> jstring {
    call(env, |env| {
        Ok(text(see(&string(env, &what)?, id, &string(env, &q)?)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wordsDo<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    op: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(act(&parse(&string(env, &op)?)))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wordsNet<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    op: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(net(&parse(&string(env, &op)?)))))
}

fn parse(s: &str) -> Value {
    serde_json::from_str(s).unwrap_or_default()
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wordsFigure<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    key: jlong,
    w: jint,
    h: jint,
) -> jbyteArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let u = |x: jint| u32::try_from(x).unwrap_or(0);
        Ok(match figure(key, u(w), u(h)) {
            Some(b) => env.byte_array_from_slice(&b)?.into_raw(),
            None => std::ptr::null_mut(),
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wordsHits<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    s: JString<'l>,
) -> jintArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let v = hits(&string(env, &s)?);
        let a: JIntArray = env.new_int_array(v.len() as i32)?;
        env.set_int_array_region(&a, 0, &v)?;
        Ok(a.into_raw())
    })
}

#[cfg(test)]
#[path = "words_test.rs"]
mod tests;
