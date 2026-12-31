//! 我的單字在這台的那份：清單、還沒送的（存、改、刪、評分）、複習到哪張。
//! 按下去先記這裡、畫面馬上看得到，再送後端；斷網、直接關 App 都不會丟，重送不會算兩次（`client_id`）。
//! 同一個字的照順序送；某個字後端一直出錯，只有它停著等，別的字照送。
//!
//! 綁帳號：只有 [`Words::bind`] 能換人，換了人就整份清掉；其他每一步都核對是不是同一個人，
//! 登出後才回來的結果不會寫進來、上一個人的佇列不會用下一個人的金鑰送。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use super::text::{key, Known};
use super::{mean, today, Draft, Item, Line, List, Lookup, Today, Unsure, WordCard, WordDeck};
use crate::api::{new_client_id, utc_now, ApiError, Client};
use crate::wiki_read::Grade;

const STATE: &str = "words.json";
const LIST: &str = "words-list.json";
/// 後端一張最多留幾句
const MAX_LINES: usize = 20;
/// 連續這麼多個字後端都出錯：是後端壞了，不是那幾個字，這一輪先停
const DOWN: u32 = 3;
/// 後端的字典最多等這麼久（秒）、查字最多錯這麼多次，再來就先送字
const SOON: i64 = 180;
const LOOKS: u32 = 3;

/// 還沒送的一件事
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Op {
    Save {
        draft: Box<Draft>,
        /// 清單裡先給的編號（負的）
        temp: i64,
    },
    /// 復原剛才那次存
    Unsave {
        client_id: String,
        did: Did,
    },
    Edit {
        id: i64,
        zh: Option<String>,
        sense_ids: Option<Vec<String>>,
        /// 點的當時那幾個意思的字：之後編號對不到也有字可以放
        #[serde(default)]
        said: Option<super::Meant>,
    },
    Delete {
        id: i64,
        /// 復原用的；舊版 App 排的沒有
        #[serde(default)]
        client_id: Option<String>,
    },
    /// 復原剛才那次刪：整張放回來
    Restore {
        client_id: String,
        item: Box<Item>,
    },
    Grade {
        key: String,
        grade: String,
        client_id: String,
        graded_at: String,
    },
    Undo {
        key: String,
        client_id: String,
    },
    Unretire {
        key: String,
        prev_due: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Queued {
    n: u64,
    /// 送過了（不知道後端有沒有收到）
    tried: bool,
    /// 沒送成幾次：多的排後面，才不會每次都先卡在它
    #[serde(default)]
    failed: u32,
    op: Op,
}

/// 存一次在清單上做了什麼，復原時照著拿掉
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Did {
    id: i64,
    /// 新的一張（不是的話只加了一句）
    added: bool,
    line: Option<(Option<String>, Option<i64>)>,
    /// 沒有時間的句子（她說的）用字認
    #[serde(default)]
    text: String,
}

/// 拿掉的那張，復原時放回去
#[derive(Clone)]
enum Taken {
    /// 後端有的
    Item(Box<Item>),
    /// 還沒送到後端的：那幾件原本排著的事
    Ops(Vec<Op>),
}

/// 今天複習到哪
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    /// 台北的哪一天
    pub day: i64,
    pub cards: Vec<WordCard>,
    /// 翻面了
    pub shown: bool,
    /// 評完幾張（忘了的要到再評過才算）
    pub done: u32,
    /// 停在複習畫面：關掉 App 再開要回到這裡
    pub open: bool,
    /// 這天的牌拿到過：沒拿到不能說「做完了」
    dealt: bool,
    last: Option<Last>,
}

impl Session {
    pub fn card(&self) -> Option<&WordCard> {
        self.cards.first()
    }

    /// 今天的牌拿到過
    pub fn dealt(&self) -> bool {
        self.dealt && self.day == today()
    }

    /// 有上一張可以復原
    pub fn can_undo(&self) -> bool {
        self.last.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Last {
    card: WordCard,
    grade: String,
    client_id: String,
    prev_due: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct State {
    who: Option<String>,
    seq: u64,
    ops: Vec<Queued>,
    session: Option<Session>,
}

#[derive(Default)]
struct Inner {
    state: State,
    list: List,
    /// 清單拿到過（不是「還不知道」）
    known: bool,
    /// 送出去的存：復原時要知道後端給了哪張
    sent: HashMap<String, Did>,
    /// 剛拿掉的（復原用的編號）；App 重開就不能復原了
    taken: HashMap<String, Taken>,
    /// 後端說放回去了的：下次拿到清單要真的看得到
    back: Vec<(i64, String)>,
    /// 先給的編號 → 後端的（畫面手上可能還拿著舊的）
    real: HashMap<i64, i64>,
    view: Arc<View>,
}

/// 畫面要的：清單已經疊上還沒送的
#[derive(Debug, Clone, Default, PartialEq)]
pub struct View {
    /// 每變一次加一
    pub rev: u64,
    pub items: Vec<Item>,
    pub today: Today,
    /// 拿到過清單；false 是第一次、還不知道有沒有
    pub known: bool,
    /// 還有幾件沒送成
    pub waiting: usize,
    pub words: Known,
    pub session: Option<Session>,
    real: HashMap<i64, i64>,
}

impl View {
    /// 先給的編號換成後端的之後，拿舊的也找得到
    pub fn item(&self, id: i64) -> Option<&Item> {
        let id = self.real.get(&id).copied().unwrap_or(id);
        self.items.iter().find(|i| i.id == id)
    }

    /// 這個字存過了沒
    pub fn has(&self, word: &str) -> Option<&Item> {
        let k = key(word);
        self.items.iter().find(|i| key(&i.word) == k)
    }

    /// 今天還剩幾張：複習到一半用手上的，不然用後端算的
    pub fn left(&self) -> u32 {
        match self.session.as_ref().filter(|s| s.day == today()) {
            Some(s) if !s.cards.is_empty() => s.cards.len() as u32,
            _ => self.today.left,
        }
    }
}

/// 存下去的結果
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stored {
    /// 新的一張；帶復原用的 client_id
    Added(String),
    /// 這個字有了，多一句
    Line(String),
    /// 這句存過了
    Same,
}

/// 送完一輪
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Synced {
    /// 後端不收、丟掉的（給使用者看的原因）
    pub dropped: Vec<String>,
    /// 還有幾件沒送
    pub left: usize,
    /// 要重新登入
    pub login: bool,
    /// 沒連上、沒拿到、後端出錯的原因
    pub err: Option<String>,
    /// 整輪停下來了（沒連上、後端壞了）。false 又有 `err`：只有那幾個字沒送成
    pub halt: bool,
    /// 清單跟著變了（存、收回、刪、不再出送到了）：今天幾張要再拿一次清單才對
    pub moved: bool,
}

pub struct Words {
    dir: PathBuf,
    inner: Mutex<Inner>,
    /// 同時只送一輪：順序才不會亂；拿清單也在裡面，免得拿到一半又送成一筆、蓋回舊的
    sending: Mutex<()>,
    /// 上次問的時候，後端的字典載好了
    dict: AtomicBool,
}

fn who(api: &Client) -> Option<String> {
    let t = api.bearer().ok()?;
    Some(crate::kept::name(&[api.site(), &t, "words"]))
}

fn read<T: serde::de::DeserializeOwned>(p: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(p).ok()?).ok()
}

/// 查到的
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Look {
    pub words: Vec<Lookup>,
    /// 後端的字典還在準備：過幾秒再問
    pub soon: bool,
}

/// 字典裡一定有的字
const COMMON: &str = "time";

impl Words {
    /// 讀不到、壞掉都當沒有
    pub(crate) fn open(dir: &Path) -> Words {
        let state: State = read(&dir.join(STATE)).unwrap_or_default();
        let list = state.who.as_ref().and_then(|_| read(&dir.join(LIST)));
        let mut i = Inner {
            state,
            known: list.is_some(),
            list: list.unwrap_or_default(),
            ..Inner::default()
        };
        i.show();
        Words {
            dir: dir.into(),
            inner: Mutex::new(i),
            sending: Mutex::new(()),
            dict: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn write<T: Serialize>(&self, name: &str, v: &T) {
        let done = crate::cache::replace(&self.dir.join(name), |f| {
            serde_json::to_writer(f, v).map_err(io::Error::from)
        });
        if let Err(e) = done {
            eprintln!("nook: 單字存不進這台：{e}");
        }
    }

    /// 改了狀態：存檔、重算畫面
    fn done(&self, i: &mut Inner) {
        self.write(STATE, &i.state);
        i.show();
    }

    /// 登入了（或 App 重開）：這台記的是別人的就整份清掉。只有這裡能換人
    pub fn bind(&self, api: &Client) {
        let me = who(api);
        let mut i = self.lock();
        if me.is_none() || i.state.who == me {
            return;
        }
        let rev = i.view.rev;
        *i = Inner::default();
        i.view = Arc::new(View {
            rev,
            ..View::default()
        });
        i.state.who = me;
        let _ = fs::remove_file(self.dir.join(LIST));
        self.done(&mut i);
    }

    /// 登出、金鑰過期
    pub(crate) fn clear(&self) -> io::Result<()> {
        let mut i = self.lock();
        let rev = i.view.rev;
        *i = Inner::default();
        i.view = Arc::new(View {
            rev: rev + 1,
            ..View::default()
        });
        let gone = |n: &str| match fs::remove_file(self.dir.join(n)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
        gone(STATE).and(gone(LIST))
    }

    pub fn view(&self) -> Arc<View> {
        self.lock().view.clone()
    }

    /// 這台綁的是不是 `api` 那個人；不是就 None
    fn mine(&self, api: &Client) -> Option<MutexGuard<'_, Inner>> {
        let me = who(api)?;
        Some(self.lock()).filter(|i| i.state.who.as_ref() == Some(&me))
    }

    /// 改一下狀態；`api` 不是這台綁的那個人就什麼都不做
    fn change<T>(&self, api: &Client, f: impl FnOnce(&mut Inner) -> T) -> Option<T> {
        let mut i = self.mine(api)?;
        let r = f(&mut i);
        self.done(&mut i);
        Some(r)
    }

    /// 存一個字。登出了是 None
    pub fn save(&self, api: &Client, draft: Draft) -> Option<Stored> {
        self.change(api, |i| {
            let mut draft = draft;
            let did = i.did(&draft);
            // 存過的字換意思：用改的（整組換掉）。跟著那句存的話，後端只會把意思加上去
            let mean = (!did.added)
                .then(|| {
                    let ids = std::mem::take(&mut draft.body.sense_ids);
                    let zh = draft.body.zh.take();
                    (zh.is_some() || !ids.is_empty()).then(|| Op::Edit {
                        id: did.id,
                        zh,
                        said: super::said(&draft.look.senses, &ids),
                        sense_ids: Some(ids),
                    })
                })
                .flatten();
            if !did.added && did.line.is_none() {
                if let Some(op) = mean {
                    i.push(op);
                    i.refresh_card(did.id);
                }
                return Stored::Same;
            }
            let id = draft.body.client_id.clone();
            let temp = did.id;
            i.push(Op::Save {
                draft: Box::new(draft),
                temp,
            });
            i.sent.insert(id.clone(), did.clone());
            if let Some(op) = mean {
                i.push(op);
                i.refresh_card(did.id);
            }
            match did.added {
                true => Stored::Added(id),
                false => Stored::Line(id),
            }
        })
    }

    /// 復原剛才那次存，或剛才那次拿掉（回 true）
    pub fn unsave(&self, api: &Client, client_id: &str) -> bool {
        self.change(api, |i| {
            if let Some(t) = i.taken.remove(client_id) {
                i.restore(client_id, t);
                return true;
            }
            let mine = |q: &Queued| matches!(&q.op, Op::Save { draft, .. } if draft.body.client_id == client_id);
            if let Some(at) = i.state.ops.iter().position(|q| mine(q) && !q.tried) {
                if let Op::Save { temp, .. } = i.state.ops.remove(at).op {
                    i.alone(temp);
                }
                return false;
            }
            let did = i.sent.get(client_id).cloned().unwrap_or_default();
            i.push(Op::Unsave {
                client_id: client_id.into(),
                did,
            });
            false
        })
        .unwrap_or(false)
    }

    /// 自己寫意思；空的＝拿掉自己寫的
    pub fn write_zh(&self, api: &Client, id: i64, zh: &str) {
        let zh = zh.trim().chars().take(super::MAX_ZH).collect();
        self.edit(api, id, Some(zh), None);
    }

    /// 挑字典的意思
    pub fn pick(&self, api: &Client, id: i64, sense_ids: Vec<String>) {
        self.edit(api, id, None, Some(sense_ids));
    }

    fn edit(&self, api: &Client, id: i64, zh: Option<String>, sense_ids: Option<Vec<String>>) {
        self.change(api, |i| {
            // 剛刪掉、沒存成的：沒有這張可以改
            let Some(x) = i.view.item(id) else {
                return;
            };
            let id = x.id;
            let said = (sense_ids.as_ref()).and_then(|ids| super::said(&x.senses, ids));
            i.push(Op::Edit {
                id,
                zh,
                sense_ids,
                said,
            });
            i.refresh_card(id);
        });
    }

    /// 整張拿掉。回那張、和復原用的編號（給 [`Words::unsave`]）
    pub fn take(&self, api: &Client, id: i64) -> Option<(Item, String)> {
        self.change(api, |i| {
            let item = i.view.item(id)?.clone();
            let id = item.id;
            let undo = new_client_id();
            if id > 0 {
                i.push(Op::Delete {
                    id,
                    client_id: Some(undo.clone()),
                });
                i.taken
                    .insert(undo.clone(), Taken::Item(Box::new(item.clone())));
                i.drop_card(&format!("word:{id}"));
                return Some((item, undo));
            }
            let ops = (i.state.ops.iter()).filter(|q| match &q.op {
                Op::Edit { id: x, .. } | Op::Save { temp: x, .. } => *x == id,
                _ => false,
            });
            let ops = ops.map(|q| q.op.clone()).collect();
            i.taken.insert(undo.clone(), Taken::Ops(ops));
            // 後端還沒收到的：沒送過的直接拿掉；送過的收回那次存（那個字別台可能早就有了，不能整張刪）
            let mut back = Vec::new();
            i.state.ops.retain(|q| match &q.op {
                Op::Edit { id: x, .. } => *x != id,
                Op::Save { draft, temp } if *temp == id => {
                    if q.tried {
                        back.push(draft.body.client_id.clone());
                    }
                    q.tried
                }
                _ => true,
            });
            for client_id in back {
                // App 重開過就不記得那次存做了什麼：這張是先放的，整張拿掉
                let did = i.sent.get(&client_id).cloned().unwrap_or(Did {
                    id,
                    added: true,
                    ..Did::default()
                });
                i.push(Op::Unsave { client_id, did });
            }
            Some((item, undo))
        })?
    }

    /// 不再出／再放回來（單字庫頁按的；複習時用 [`Words::grade`]）
    pub fn retire(&self, api: &Client, id: i64, off: bool) {
        self.change(api, |i| {
            let Some(item) = i.view.item(id).filter(|x| x.id > 0).cloned() else {
                return;
            };
            let key = item.key;
            if off {
                i.push(grade_op(&key, "retire"));
                i.drop_card(&key);
            } else {
                i.push(Op::Unretire {
                    key,
                    prev_due: item.due,
                });
            }
        });
    }

    // ---- 複習 ----

    /// 進複習、離開
    pub fn set_open(&self, api: &Client, open: bool) {
        self.change(api, |i| {
            if open || i.state.session.is_some() {
                let day = today();
                let s = i.state.session.get_or_insert_with(|| Session {
                    day,
                    ..Session::default()
                });
                s.open = open;
            }
        });
    }

    /// 翻面
    pub fn flip(&self, api: &Client) {
        self.change(api, |i| {
            if let Some(s) = i.state.session.as_mut().filter(|s| !s.cards.is_empty()) {
                s.shown = true;
            }
        });
    }

    /// 評第一張（或不再出）：忘了的排到這一輪最後再出一次
    pub fn grade(&self, api: &Client, g: Grade) {
        self.change(api, |i| {
            let Some(s) = i.state.session.as_mut().filter(|s| !s.cards.is_empty()) else {
                return;
            };
            let card = s.cards.remove(0);
            let op = grade_op(&card.key, g.wire());
            let Op::Grade { client_id, .. } = &op else {
                return;
            };
            if g == Grade::Again {
                s.cards.push(WordCard {
                    again: true,
                    is_new: false,
                    ..card.clone()
                });
            } else {
                s.done += 1;
                let left = &mut i.list.today.left;
                *left = left.saturating_sub(1);
            }
            s.shown = false;
            s.last = Some(Last {
                card,
                grade: g.wire().into(),
                client_id: client_id.clone(),
                prev_due: None,
            });
            i.push(op);
        });
    }

    /// 上一張：收回剛才的評分，回到翻面後
    pub fn undo(&self, api: &Client) {
        self.change(api, |i| {
            let Some(s) = &mut i.state.session else {
                return;
            };
            let Some(l) = s.last.take() else {
                return;
            };
            s.cards.retain(|c| c.key != l.card.key);
            if l.grade != Grade::Again.wire() {
                s.done = s.done.saturating_sub(1);
                i.list.today.left += 1;
            }
            let key = l.card.key.clone();
            s.cards.insert(0, l.card);
            s.shown = true;
            let mine = |q: &Queued| matches!(&q.op, Op::Grade { client_id, .. } if *client_id == l.client_id);
            match i.state.ops.iter().position(|q| mine(q) && !q.tried) {
                Some(at) => {
                    i.state.ops.remove(at);
                }
                None if l.grade == Grade::Retire.wire() => i.push(Op::Unretire {
                    key,
                    prev_due: l.prev_due,
                }),
                None => i.push(Op::Undo {
                    key,
                    client_id: l.client_id,
                }),
            }
        });
    }

    /// 拿今天的牌（先把沒送的送掉）。`more`：做完了再多給幾張。背景執行緒叫
    pub fn deal(&self, api: &Client, more: Option<u32>) -> Synced {
        let _one = self.sending.lock().unwrap_or_else(|e| e.into_inner());
        let mut r = self.flush(api);
        if r.halt {
            return r;
        }
        match api.word_deck(more) {
            Ok(d) => {
                self.change(api, |i| i.deal(d, today()));
            }
            Err(e) => r.failed(e),
        }
        r
    }

    // ---- 查字 ----

    /// 查一個字。後端第一次有人查才去載字典（約一分鐘），那之前查到的都沒有意思：
    /// 拿一個一定有的字問一次才分得出是「還沒準備好」還是「字典沒有」。背景執行緒叫
    pub fn look(
        &self,
        api: &Client,
        text: &str,
        sentence: Option<&str>,
        at: Option<(&str, i64)>,
    ) -> Result<Look, ApiError> {
        let has = |v: &[Lookup]| v.iter().any(|l| l.senses.iter().any(|s| s.from == "dict"));
        let ask = || {
            let v = api.word_look(text, sentence, at)?;
            self.dress(api, &v);
            Ok::<_, ApiError>(v)
        };
        let mut words = ask()?;
        if has(&words) {
            self.dict.store(true, Ordering::Relaxed);
        }
        // 教材、編輯寫的意思先給。以前載好過也要問：後端更新、重開之後又要再載一次
        let bare = words.iter().all(|l| l.senses.is_empty());
        if bare {
            let ready = api.word_look(COMMON, None, None).is_ok_and(|v| has(&v));
            let was = self.dict.swap(ready, Ordering::Relaxed);
            if !ready {
                return Ok(Look { words, soon: true });
            }
            if !was {
                words = ask()?; // 剛好在這中間載好
            }
        }
        Ok(Look { words, soon: false })
    }

    /// 查到的字存過，例句、圖、歌比手上的清單新：換上（舊的後端什麼都沒給，不動）
    fn dress(&self, api: &Client, got: &[Lookup]) {
        let new = |l: &&Lookup| {
            !l.examples.is_empty()
                || l.illustration.is_some()
                || l.song.is_some()
                || !l.making.is_empty()
        };
        let got: Vec<(i64, &Lookup)> = (got.iter().filter(new))
            .filter_map(|l| Some((l.mine.as_ref()?.id, l)))
            .collect();
        if got.is_empty() {
            return;
        }
        self.change(api, |i| {
            for (id, l) in &got {
                if let Some(x) = i.list.items.iter_mut().find(|x| x.id == *id) {
                    x.dress(&l.examples, &l.illustration, &l.song, &l.making);
                }
            }
            self.write(LIST, &i.list);
            i.recheck();
        });
    }

    // ---- 送後端 ----

    /// 照順序送還沒送的，再拿一次清單。背景執行緒叫
    pub fn sync(&self, api: &Client) -> Synced {
        let _one = self.sending.lock().unwrap_or_else(|e| e.into_inner());
        let mut r = self.flush(api);
        if r.halt {
            return r;
        }
        match api.words_mine() {
            Ok(mut l) => {
                self.change(api, |i| {
                    i.known = true;
                    l.today = i.today(l.today);
                    for (id, word) in std::mem::take(&mut i.back) {
                        // 之後又拿掉的不算
                        let gone = |o: &Queued| matches!(o.op, Op::Delete { id: x, .. } if x == id);
                        if !l.items.iter().any(|x| x.id == id) && !i.state.ops.iter().any(gone) {
                            r.dropped
                                .push(format!("「{word}」沒放回來，要的話再存一次"));
                        }
                    }
                    for x in l.items.iter_mut().filter(|x| x.zh.is_empty()) {
                        x.keep(i.list.items.iter().find(|o| o.id == x.id));
                    }
                    if i.list != l {
                        self.write(LIST, &l);
                        i.list = l;
                    }
                    i.recheck();
                });
            }
            Err(e) => r.failed(e),
        }
        r
    }

    /// 只送，不拿清單。背景執行緒叫
    pub fn push(&self, api: &Client) -> Synced {
        let _one = self.sending.lock().unwrap_or_else(|e| e.into_inner());
        self.flush(api)
    }

    fn flush(&self, api: &Client) -> Synced {
        let mut r = Synced::default();
        // 這一輪先不送的字；連著幾個出錯
        let (mut wait, mut bad) = (HashSet::new(), 0);
        // 換了人、登出了：next 給 None，停
        while let Some(q) = self.next(api, &wait) {
            let e = match self.fill(api, &q) {
                // 換成原形了，可能跟別件是同一個字：重排一次
                Some(Fill::Known) => continue,
                Some(Fill::Soon) => {
                    wait.insert(lane(&q.op));
                    continue;
                }
                Some(Fill::Err(e)) => e,
                None => {
                    // 查的時候他可能按了復原：沒有了就不送
                    let Some(q) = self.start(api, q.n) else {
                        continue;
                    };
                    let Some(e) = self.send(api, &q, &mut r) else {
                        bad = 0;
                        continue;
                    };
                    e
                }
            };
            // 沒連上、要登入的不算它的錯：下次照原來的順序
            if !only_this(&e) {
                r.failed(e);
                break;
            }
            self.quiet(api, |i| i.op(q.n).map(|q| q.failed += 1));
            bad += 1;
            if bad >= DOWN {
                r.failed(e);
                break;
            }
            // 查的時候可能換成別張了，照現在的
            let l = self.quiet(api, |i| i.op(q.n).map(|q| lane(&q.op)));
            wait.insert(l.flatten().unwrap_or_else(|| lane(&q.op)));
            r.err = Some(e.to_string());
        }
        r.left = self.view().waiting;
        r
    }

    /// 送一件。要留著等下次的回原因；送成了、後端不收（丟掉）是 None
    fn send(&self, api: &Client, q: &Queued, r: &mut Synced) -> Option<ApiError> {
        let got = match send(api, &q.op) {
            Err(e) if stays(&q.op, &e) => return Some(e),
            Err(e) => {
                eprintln!("nook: 單字後端不收：{e}");
                r.dropped.push(sorry(&q.op, &e));
                self.change(api, |i| {
                    i.finish(q.n, None);
                    i.lose(&q.op, &e);
                    self.write(LIST, &i.list);
                });
                return None;
            }
            Ok(got) => got,
        };
        r.moved |= match &q.op {
            Op::Grade { grade, .. } => grade == Grade::Retire.wire(),
            Op::Edit { .. } | Op::Undo { .. } => false,
            _ => true,
        };
        self.change(api, |i| {
            i.finish(q.n, Some(got));
            self.write(LIST, &i.list);
        });
        None
    }

    /// 下一件：每個字最前面的那件裡，沒失敗過的、早按的先
    fn next(&self, api: &Client, wait: &HashSet<String>) -> Option<Queued> {
        let i = self.mine(api)?;
        let mut seen = HashSet::new();
        let ops = i.state.ops.iter().filter(|q| {
            let l = lane(&q.op);
            !wait.contains(&l) && seen.insert(l)
        });
        ops.min_by_key(|q| (q.failed, q.n)).cloned()
    }

    /// 要送了：先記下送過（重送要認得）。已經收回的是 None
    fn start(&self, api: &Client, n: u64) -> Option<Queued> {
        self.quiet(api, |i| {
            let q = i.op(n)?;
            q.tried = true;
            Some(q.clone())
        })?
    }

    /// 還沒查到就存的字，先去查。None 是可以送了
    fn fill(&self, api: &Client, q: &Queued) -> Option<Fill> {
        let Op::Save { draft, .. } = &q.op else {
            return None;
        };
        let ask = draft.ask.as_ref()?;
        let line = draft.body.line.as_ref();
        let at = line.and_then(|l| Some((l.video_id.as_deref()?, l.start_ms?)));
        let got = self.look(api, &ask.text, line.map(|l| &*l.text), at);
        let set = |f: &dyn Fn(&mut Unsure)| {
            self.quiet(api, |i| {
                if let Some(Op::Save { draft, .. }) = i.op(q.n).map(|q| &mut q.op) {
                    draft.ask.as_mut().map(f);
                }
            });
        };
        match got {
            Ok(l) if l.soon && now() - ask.soon.unwrap_or_else(now) < SOON => {
                set(&|a| a.soon = a.soon.or_else(|| Some(now())));
                Some(Fill::Soon)
            }
            Ok(l) => {
                let look = l.words.into_iter().next().unwrap_or_default();
                self.change(api, |i| i.fill(q.n, look));
                Some(Fill::Known)
            }
            Err(e) if only_this(&e) && ask.failed + 1 >= LOOKS => None,
            Err(e) if e.retryable() || matches!(e, ApiError::Unauthorized) => {
                set(&|a| a.failed += u32::from(only_this(&e)));
                Some(Fill::Err(e))
            }
            // 沒有查字的後端（404）、它看不懂的字：先送字，沒送成下次再查
            Err(_) => None,
        }
    }

    /// 同 [`Words::change`]，但畫面沒變：只存檔
    fn quiet<T>(&self, api: &Client, f: impl FnOnce(&mut Inner) -> T) -> Option<T> {
        let mut i = self.mine(api)?;
        let r = f(&mut i);
        self.write(STATE, &i.state);
        Some(r)
    }
}

impl Synced {
    fn failed(&mut self, e: ApiError) {
        self.login = matches!(e, ApiError::Unauthorized);
        self.err = Some(e.to_string());
        self.halt = true;
    }
}

/// 這件事是哪個字的（複習卡的鍵）：同一個字的要照順序
fn lane(op: &Op) -> String {
    match op {
        Op::Save { temp: id, .. } | Op::Edit { id, .. } | Op::Delete { id, .. } => {
            format!("word:{id}")
        }
        Op::Restore { item, .. } => format!("word:{}", item.id),
        Op::Unsave { did, .. } => format!("word:{}", did.id),
        Op::Grade { key, .. } | Op::Undo { key, .. } | Op::Unretire { key, .. } => key.clone(),
    }
}

/// 只有這件送不成（後端對這個字出錯）；不是的話整輪停：沒連上、要登入、叫我們慢一點、還沒有這個功能
fn only_this(e: &ApiError) -> bool {
    matches!(
        e,
        ApiError::Http(500..=599) | ApiError::Refused(500..=599, _)
    )
}

fn now() -> i64 {
    (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH))
        .map_or(0, |d| d.as_secs() as i64)
}

fn grade_op(key: &str, grade: &str) -> Op {
    Op::Grade {
        key: key.into(),
        grade: grade.into(),
        client_id: new_client_id(),
        graded_at: utc_now(),
    }
}

/// 送成了回的
enum Got {
    /// 是不是新的一張；沒有卡是 None
    Saved(bool, Option<Box<Item>>),
    Item(Box<Item>),
    Graded(super::Graded),
    None,
}

fn send(api: &Client, op: &Op) -> Result<Got, ApiError> {
    let item = |i| Got::Item(Box::new(i));
    Ok(match op {
        Op::Save { draft, .. } => {
            let (new, i) = api.word_save(&draft.body)?;
            Got::Saved(new, i.map(Box::new))
        }
        Op::Unsave { client_id, .. } | Op::Restore { client_id, .. } => {
            api.word_unsave(client_id)?;
            Got::None
        }
        Op::Edit {
            id, zh, sense_ids, ..
        } => {
            let body = match (zh, sense_ids) {
                (Some(z), _) => serde_json::json!({ "zh": z }),
                // 自己寫過的要一起清掉，不然後端還是用寫的那個
                (_, s) => serde_json::json!({ "sense_ids": s, "zh": "" }),
            };
            item(api.word_edit(*id, &body)?)
        }
        Op::Delete { id, client_id } => match api.word_delete(*id, client_id.as_deref()) {
            Err(e) if e.gone() && !matches!(e, ApiError::Http(403)) => Got::None,
            r => {
                r?;
                Got::None
            }
        },
        Op::Grade {
            key,
            grade,
            client_id,
            graded_at,
        } => Got::Graded(api.word_grade(&serde_json::json!({
            "key": key, "grade": grade, "client_id": client_id, "graded_at": graded_at }))?),
        Op::Undo { key, client_id } => {
            let body = serde_json::json!({ "key": key, "grade": "undo", "client_id": client_id });
            Got::Graded(api.word_grade(&body)?)
        }
        Op::Unretire { key, prev_due } => {
            let body = serde_json::json!({ "key": key, "grade": "unretire", "prev_due": prev_due });
            Got::Graded(api.word_grade(&body)?)
        }
    })
}

/// 這個錯要留著等下次送（不是丟掉）
fn stays(op: &Op, e: &ApiError) -> bool {
    let code = match e {
        ApiError::Http(s) | ApiError::Refused(s, _) => *s,
        // 送到了、回的讀不懂：重送會回同一份，留著只會卡住後面的
        ApiError::Parse(_) | ApiError::TooLarge(_) => return false,
        _ => return true,
    };
    // 存一個字不會 404、405：那是後端還沒有這個功能，等它
    e.retryable() || code == 403 || (matches!(op, Op::Save { .. }) && matches!(code, 404 | 405))
}

/// 丟掉的跟使用者說一聲
fn sorry(op: &Op, e: &ApiError) -> String {
    let code = match e {
        ApiError::Http(s) | ApiError::Refused(s, _) => *s,
        _ => 0,
    };
    match (op, code) {
        (Op::Undo { .. }, 409) => "這張後來又複習過，不能復原".into(),
        (Op::Save { draft, .. }, _) => format!("「{}」沒存成：{e}", draft.body.word),
        (Op::Restore { item, .. }, _) => format!("「{}」沒放回來：{e}", item.word),
        (_, 404) => "這張已經刪掉了".into(),
        _ => format!("單字有一筆沒存成：{e}"),
    }
}

/// 查字的結果
enum Fill {
    /// 記下來了
    Known,
    /// 字典還在準備
    Soon,
    Err(ApiError),
}

impl Inner {
    fn op(&mut self, n: u64) -> Option<&mut Queued> {
        self.state.ops.iter_mut().find(|q| q.n == n)
    }

    /// 先存的字查到了：換成原形；那個字早就有一張，就變成多一句
    fn fill(&mut self, n: u64, look: Lookup) {
        let Some(Op::Save { draft, temp }) = self.op(n).map(|q| &mut q.op) else {
            return;
        };
        draft.known(look);
        let (word, temp) = (draft.body.word.clone(), *temp);
        let Some(to) = (self.view.items.iter())
            .find(|i| i.id != temp && key(&i.word) == key(&word))
            .map(|i| i.id)
        else {
            return;
        };
        self.rename(temp, to);
        for d in self.sent.values_mut().filter(|d| d.id == to) {
            d.added = false;
        }
    }

    fn push(&mut self, op: Op) {
        self.state.seq += 1;
        let n = self.state.seq;
        self.state.ops.push(Queued {
            n,
            tried: false,
            failed: 0,
            op,
        });
    }

    /// 拿掉的放回來
    fn restore(&mut self, client_id: &str, t: Taken) {
        match t {
            Taken::Item(item) => {
                let mine = |q: &Queued| matches!(&q.op, Op::Delete { client_id: Some(c), .. } if c == client_id);
                match (self.state.ops.iter()).position(|q| mine(q) && !q.tried) {
                    Some(at) => {
                        self.state.ops.remove(at);
                    }
                    None => self.push(Op::Restore {
                        client_id: client_id.into(),
                        item,
                    }),
                }
            }
            // 收回過的編號後端不再收：換新的再存一次
            Taken::Ops(ops) => {
                for mut op in ops {
                    if let Op::Save { draft, .. } = &mut op {
                        draft.body.client_id = new_client_id();
                    }
                    self.push(op);
                }
            }
        }
    }

    /// 這次存會在（疊好的）清單上做什麼
    fn did(&mut self, d: &Draft) -> Did {
        let line = d.body.line.as_ref();
        let mut did = match self.view.has(&d.body.word) {
            None => Did {
                id: -(self.state.seq as i64) - 1,
                added: true,
                ..Did::default()
            },
            Some(i) => Did {
                id: i.id,
                ..Did::default()
            },
        };
        let item = self.view.has(&d.body.word);
        if let Some(l) = line.filter(|l| !item.is_some_and(|i| i.has_line(Some(l)))) {
            did.line = Some((l.video_id.clone(), l.start_ms));
            did.text.clone_from(&l.text);
        }
        did
    }

    /// 第 `n` 件處理完了
    fn finish(&mut self, n: u64, got: Option<Got>) {
        let Some(at) = self.state.ops.iter().position(|q| q.n == n) else {
            return;
        };
        let op = self.state.ops.remove(at).op;
        let Some(got) = got else {
            return;
        };
        match (op, got) {
            // 收回比存先到、或重送時那個字已經刪了：沒有卡，先放的那張拿掉
            (Op::Save { draft, temp }, Got::Saved(_, None)) => {
                self.alone(temp);
                self.sent.remove(&draft.body.client_id);
            }
            (Op::Save { draft, temp }, Got::Saved(added, Some(i))) => {
                if temp != i.id {
                    self.rename(temp, i.id);
                }
                if let Some(d) = self.sent.get_mut(&draft.body.client_id) {
                    d.id = i.id;
                    // 別台早就有了：復原不能整張刪
                    d.added &= added;
                }
                self.put(*i);
            }
            (Op::Edit { .. }, Got::Item(i)) => self.put(*i),
            (Op::Unsave { did, .. }, _) => unsave(&mut self.list.items, &did),
            (Op::Delete { id, .. }, _) => self.list.items.retain(|i| i.id != id),
            (Op::Restore { item, .. }, _) => {
                self.back.push((item.id, item.word.clone()));
                back(&mut self.list.items, *item);
            }
            (
                Op::Grade {
                    key,
                    grade,
                    client_id,
                    ..
                },
                Got::Graded(g),
            ) => {
                let retire = grade == Grade::Retire.wire();
                let last = self.state.session.as_mut().and_then(|s| s.last.as_mut());
                if let Some(l) = last.filter(|l| l.client_id == client_id) {
                    l.prev_due = g.prev_due.clone();
                }
                // 收回「不再出」還在排隊：補上原本的到期日
                for q in &mut self.state.ops {
                    match &mut q.op {
                        Op::Unretire { key: k, prev_due } if retire && *k == key => {
                            *prev_due = prev_due.take().or(g.prev_due.clone());
                        }
                        _ => {}
                    }
                }
                self.graded(&key, retire, g);
            }
            (Op::Undo { key, .. } | Op::Unretire { key, .. }, Got::Graded(g)) => {
                self.graded(&key, false, g)
            }
            _ => {}
        }
    }

    fn graded(&mut self, key: &str, retire: bool, g: super::Graded) {
        let Some(i) = self.list.items.iter_mut().find(|i| i.key == key) else {
            return;
        };
        if retire {
            i.state = "retired".into();
            return;
        }
        if g.applied == Some(false) {
            return;
        }
        i.due = g.due.or(i.due.take());
        i.interval_days = g.interval_days.or(i.interval_days);
        i.state = match i.interval_days {
            Some(d) if d >= 21. => "known",
            _ => "learning",
        }
        .into();
    }

    /// 後端給的那筆放進清單：有就換掉，沒有就放最前面
    fn put(&mut self, mut item: Item) {
        item.keep(self.list.items.iter().find(|i| i.id == item.id));
        match self.list.items.iter_mut().find(|i| i.id == item.id) {
            Some(i) => *i = item,
            None => self.list.items.insert(0, item),
        }
        self.known = true;
    }

    /// 先給的編號換成後端的
    fn rename(&mut self, temp: i64, to: i64) {
        // 換過不只一次的（先併到另一張先給的，那張再換成後端的）：最早的那個也要對得到
        for v in self.real.values_mut().filter(|v| **v == temp) {
            *v = to;
        }
        if temp < 0 {
            self.real.insert(temp, to);
        }
        for q in &mut self.state.ops {
            match &mut q.op {
                Op::Edit { id, .. } | Op::Delete { id, .. } | Op::Save { temp: id, .. }
                    if *id == temp =>
                {
                    *id = to
                }
                Op::Unsave { did, .. } if did.id == temp => did.id = to,
                _ => {}
            }
        }
        for d in self.sent.values_mut().filter(|d| d.id == temp) {
            d.id = to;
        }
    }

    /// 那次存沒了（沒存成、還沒送就復原）：跟著它的改意思也不用送了。
    /// 同一個字還有別句等著存的，那張還在，改意思留著
    fn alone(&mut self, temp: i64) {
        let mut ops = self.state.ops.iter();
        let more = ops.any(|q| matches!(&q.op, Op::Save { temp: t, .. } if *t == temp));
        if temp < 0 && !more {
            (self.state.ops).retain(|q| !matches!(&q.op, Op::Edit { id, .. } if *id == temp));
        }
    }

    /// 後端不收：說沒有這張的，清單和牌裡也拿掉
    fn lose(&mut self, op: &Op, e: &ApiError) {
        let gone = matches!(e, ApiError::Http(404) | ApiError::Refused(404, _));
        let key = match op {
            Op::Save { temp, .. } => return self.alone(*temp),
            Op::Edit { id, .. } if gone => format!("word:{id}"),
            Op::Grade { key, .. } | Op::Undo { key, .. } | Op::Unretire { key, .. } if gone => {
                key.clone()
            }
            _ => return,
        };
        (self.list.items).retain(|i| format!("word:{}", i.id) != key);
        self.drop_card(&key);
    }

    fn drop_card(&mut self, key: &str) {
        if let Some(s) = &mut self.state.session {
            if s.cards.first().is_some_and(|c| c.key == key) {
                s.shown = false;
            }
            s.cards.retain(|c| c.key != key);
        }
    }

    /// 拿到新的清單：別台刪掉、複習過、按了不再出的，從今天的牌裡拿掉。這台忘了要再出的、還沒送的、
    /// 多拿的（本來就還沒到期）留著
    fn recheck(&mut self) {
        let Some(s) = &mut self.state.session else {
            return;
        };
        // 例句、圖、歌是存了字以後才做好的：手上的牌也換成新的
        for w in s.cards.iter_mut().filter_map(|c| c.word.as_mut()) {
            if let Some(i) = self.list.items.iter().find(|i| i.id == w.id) {
                w.dress(&i.examples, &i.illustration, &i.song, &i.making);
            }
        }
        let s = &*s;
        let gone = |c: &&WordCard| {
            let Some(w) = c.word.as_ref().filter(|w| w.id > 0 && !c.again) else {
                return false;
            };
            let mut ops = self.state.ops.iter();
            if ops.any(|q| matches!(&q.op, Op::Grade { key, .. } | Op::Undo { key, .. } | Op::Unretire { key, .. } if *key == c.key)) {
                return false;
            }
            match self.list.items.iter().find(|i| i.id == w.id) {
                Some(i) => i.rests() && !w.rests(),
                None => true,
            }
        };
        let keys: Vec<String> = s.cards.iter().filter(gone).map(|c| c.key.clone()).collect();
        for k in keys {
            self.drop_card(&k);
        }
    }

    /// 改了意思：正在複習的那張也跟著改
    fn refresh_card(&mut self, id: i64) {
        self.show();
        let Some(i) = self.view.item(id).cloned() else {
            return;
        };
        let cards = self.state.session.iter_mut().flat_map(|s| &mut s.cards);
        for w in cards.filter_map(|c| c.word.as_mut()).filter(|w| w.id == id) {
            (w.zh, w.zh_from, w.zh_picked) = (i.zh.clone(), i.zh_from.clone(), i.zh_picked);
        }
    }

    /// 評過還沒送到的，後端還算在「今天剩幾張」裡
    fn today(&self, mut t: Today) -> Today {
        let mut held = HashSet::new();
        for q in &self.state.ops {
            match &q.op {
                Op::Grade { key, grade, .. } if grade != Grade::Again.wire() => held.insert(key),
                Op::Undo { key, .. } | Op::Unretire { key, .. } => held.remove(key),
                _ => continue,
            };
        }
        t.left = t.left.saturating_sub(held.len() as u32);
        t
    }

    /// 後端給了今天的牌。同一天接著原本的順序：正在看的那張不動，評過還沒送的不再放回來，忘了的留在最後
    fn deal(&mut self, d: WordDeck, day: i64) {
        self.list.today = self.today(d.today);
        let waits = |k: &str| {
            (self.state.ops.iter()).any(|q| matches!(&q.op, Op::Grade { key, .. } if key == k))
        };
        let mut new: Vec<WordCard> = d.cards.into_iter().filter(|c| !waits(&c.key)).collect();
        // 隔天再開 App：牌換今天的，人還在複習畫面
        let open = self.state.session.as_ref().is_some_and(|s| s.open);
        let old = self.state.session.take().filter(|s| s.day == day);
        let mut s = old.unwrap_or(Session {
            day,
            ..Session::default()
        });
        let mut cards = Vec::new();
        for (n, c) in s.cards.into_iter().enumerate() {
            match new.iter().position(|x| x.key == c.key) {
                Some(at) => {
                    let fresh = new.remove(at);
                    cards.push(WordCard {
                        again: c.again,
                        ..fresh
                    });
                }
                None if c.again || (n == 0 && s.shown) => cards.push(c),
                None if n == 0 => s.shown = false,
                None => {}
            }
        }
        let back = cards.iter().position(|c| c.again && c.key != cards[0].key);
        let at = back.unwrap_or(cards.len());
        cards.splice(at..at, new);
        s.cards = cards;
        s.open = open;
        s.dealt = true;
        self.state.session = Some(s);
    }

    /// 清單疊上還沒送的，算出畫面要的
    fn show(&mut self) {
        let mut items = self.list.items.clone();
        for q in &self.state.ops {
            overlay(&mut items, &q.op);
        }
        // 還沒送到的新字，後端的張數不會算到
        let fresh = items.iter().filter(|i| i.id < 0).count() as u32;
        let today = Today {
            new: self.list.today.new + fresh,
            left: self.list.today.left + fresh,
            ..self.list.today
        };
        let words = Known::new((items.iter()).map(|i| (i.id, i.word.as_str(), i.forms.as_slice())));
        self.view = Arc::new(View {
            rev: self.view.rev + 1,
            items,
            today,
            known: self.known,
            waiting: self.state.ops.len(),
            words,
            session: self.state.session.clone(),
            real: self.real.clone(),
        });
    }
}

fn overlay(items: &mut Vec<Item>, op: &Op) {
    match op {
        Op::Save { draft, temp } => {
            let k = key(&draft.body.word);
            match items.iter_mut().find(|i| key(&i.word) == k) {
                None => items.insert(0, draft.item(*temp)),
                Some(i) => {
                    if let Some(l) = draft.line().filter(|l| !has(i, l)) {
                        i.lines.push(l);
                        // 第一句留著，丟最舊的
                        if i.lines.len() > MAX_LINES {
                            i.lines.remove(1);
                        }
                    }
                }
            }
        }
        Op::Unsave { did, .. } => unsave(items, did),
        Op::Edit {
            id,
            zh,
            sense_ids,
            said,
        } => {
            let Some(i) = items.iter_mut().find(|i| i.id == *id) else {
                return;
            };
            if zh.as_deref() == Some("") {
                // 拿掉自己寫的：先放字典第一個，後端回來再換
                let s = i.senses.first();
                (i.zh, i.zh_from) = s.map_or_else(Default::default, |s| (s.say(), s.from.clone()));
                i.zh_picked = false;
            }
            mean(
                i,
                zh.as_deref(),
                sense_ids.as_deref().unwrap_or(&[]),
                said.as_ref(),
            );
        }
        Op::Delete { id, .. } => items.retain(|i| i.id != *id),
        Op::Restore { item, .. } => back(items, (**item).clone()),
        Op::Grade { key, grade, .. } if grade == Grade::Retire.wire() => {
            if let Some(i) = items.iter_mut().find(|i| i.key == *key) {
                i.state = "retired".into();
            }
        }
        Op::Unretire { key, .. } => {
            if let Some(i) = items.iter_mut().find(|i| i.key == *key) {
                i.state = "learning".into();
            }
        }
        Op::Grade { .. } | Op::Undo { .. } => {}
    }
}

fn has(i: &Item, l: &Line) -> bool {
    (i.lines.iter()).any(|x| x.same(&l.video_id, l.start_ms, &l.text))
}

/// 拿掉的放回來：照存的先後排
fn back(items: &mut Vec<Item>, item: Item) {
    if items.iter().any(|i| i.id == item.id) {
        return;
    }
    let at = items.iter().position(|i| i.saved_at < item.saved_at);
    items.insert(at.unwrap_or(items.len()), item);
}

fn unsave(items: &mut Vec<Item>, d: &Did) {
    if d.added {
        items.retain(|i| i.id != d.id);
    } else if let (Some(i), Some((v, s))) = (items.iter_mut().find(|i| i.id == d.id), &d.line) {
        i.lines.retain(|l| !l.same(v, *s, &d.text));
    }
}

#[cfg(test)]
#[path = "store_test.rs"]
mod tests;
