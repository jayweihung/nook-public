//! 每本書讀到哪，這台也記一份（書的快取資料夾裡的 `places.json`）：翻頁先記這裡再送後端，
//! 斷網、直接關 App 都不會丟，下次連得上再補送（後端照時間比，比它舊的不會蓋過去）。
//! 登出、金鑰過期跟書一起清（[`crate::cache::BookCache::clear`]）；設定頁「清掉」只清書。
//!
//! 開書時問不到上次讀到哪、這台也沒記過的那本是「不確定」：照樣記著，等問到後端真的沒有位置才送；
//! 後端有就不蓋它，畫面說一聲。

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use crate::api::{ApiError, Client, Progress};
use crate::cache::{BookCache, BookKind};
use crate::reader::{at_of, At};

const FILE: &str = "places.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum State {
    /// 後端有了
    Sent,
    /// 還沒送成
    Waiting,
    /// 還沒送，也不知道後端有沒有更後面的位置
    Unsure,
    /// 不確定的那段問到了：後端有。記的是後端那筆，這次開著時翻的不算
    There,
}

impl State {
    fn waits(self) -> bool {
        matches!(self, State::Waiting | State::Unsure)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Place {
    progress: Progress,
    state: State,
}

/// 開著的這本，頁面回報的位置怎麼處理
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Keep {
    /// 照常存
    #[default]
    Yes,
    /// 用這台記的位置開的、沒讀過的書從出處打開的（[`peek`]）：頁面第一次回報的只是開書的那頁，不存；之後翻的照常存
    SkipFirst,
    /// 不知道上次讀到哪、從頭開的
    Unsure,
    /// 後端有更前一次的位置、或只是來看某一段（[`peek`]）：這次翻的不存
    No,
}

impl Keep {
    /// 頁面回報了位置，要不要記。`jump`：頁面自己跳到那句原文，不記；開書那次已經過了，之後都是使用者翻的
    pub fn take(&mut self, jump: bool) -> bool {
        match self {
            Keep::SkipFirst | Keep::Yes if jump => {
                *self = Keep::Yes;
                false
            }
            Keep::SkipFirst => {
                *self = Keep::Yes;
                false
            }
            Keep::No => false,
            Keep::Yes | Keep::Unsure => true,
        }
    }
}

/// 一筆要送的
pub struct Due {
    id: u64,
    place: Place,
}

pub struct Places {
    file: PathBuf,
    all: Mutex<BTreeMap<u64, Place>>,
}

impl Places {
    /// 讀不到、壞掉都當沒有：只是這台的備份，後端那份還在
    pub(crate) fn open(dir: &std::path::Path) -> Self {
        let file = dir.join(FILE);
        let all = fs::read(&file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Places {
            file,
            all: Mutex::new(all),
        }
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<u64, Place>> {
        self.all.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 先寫暫存檔再改名。寫不進去還在記憶體裡，這次開著時照樣送得出去
    fn write(&self, all: &BTreeMap<u64, Place>) {
        if let Err(e) = crate::cache::replace(&self.file, |f| {
            serde_json::to_writer(f, all).map_err(io::Error::from)
        }) {
            eprintln!("nook: 讀到哪存不進這台：{e}");
        }
    }

    /// 翻到這裡了（還沒送）。`unsure`：[`Keep::Unsure`]；問到了、存過了的那本不會再變回不確定
    pub fn put(&self, id: u64, p: &Progress, unsure: bool) {
        let mut all = self.lock();
        let state = match all.get(&id).map(|x| x.state) {
            _ if !unsure => State::Waiting,
            // 畫面還沒收到「後端有」就又翻了一頁
            Some(State::There) => return,
            None | Some(State::Unsure) => State::Unsure,
            Some(State::Sent | State::Waiting) => State::Waiting,
        };
        let progress = p.clone();
        all.insert(id, Place { progress, state });
        self.write(&all);
    }

    /// 這本還沒送的那筆，交給 [`send`]。先拿好再到背景送：接著登出會把這份清掉
    pub fn due(&self, id: u64) -> Option<Due> {
        let place = self.get(id).filter(|x| x.state.waits())?;
        Some(Due { id, place })
    }

    fn get(&self, id: u64) -> Option<Place> {
        self.lock().get(&id).cloned()
    }

    /// `was` 那筆處理完了，換成 `now`（None 是拿掉）；中間又翻了頁的不動
    fn settle(&self, id: u64, was: Option<&Progress>, now: Option<Place>) {
        let mut all = self.lock();
        let same = |a: &Progress, b: &Progress| {
            (&a.location, a.page, &a.updated_at) == (&b.location, b.page, &b.updated_at)
        };
        match (all.get(&id), was) {
            (Some(x), Some(w)) if same(&x.progress, w) => {}
            (None, None) => {}
            (Some(x), None) if !x.state.waits() => {}
            _ => return,
        }
        match now {
            Some(p) => all.insert(id, p),
            None => all.remove(&id),
        };
        self.write(&all);
    }

    /// 登出、金鑰過期
    pub(crate) fn clear(&self) -> io::Result<()> {
        let mut all = self.lock();
        all.clear();
        match fs::remove_file(&self.file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

fn sent(p: &Progress) -> Option<Place> {
    Some(Place {
        progress: p.clone(),
        state: State::Sent,
    })
}

/// EPUB 記的是 CFI，PDF 是頁碼
fn kind_of(p: &Progress) -> BookKind {
    match &p.location {
        Some(l) if l.starts_with("epubcfi(") => BookKind::Epub,
        _ => BookKind::Pdf,
    }
}

/// 後端那筆讀到哪。沒有紀錄時它回第 1 頁（或 404），跟真的停在第 1 頁一樣，蓋掉也沒差
fn read_to(got: Result<Progress, ApiError>, kind: BookKind) -> Result<Option<Progress>, ApiError> {
    match got {
        Ok(p) => Ok(at_of(&p, kind)
            .is_some_and(|at| at != At::Page(1))
            .then_some(p)),
        Err(ApiError::Http(404)) => Ok(None),
        Err(e) => Err(e),
    }
}

fn words(p: &Progress, kind: BookKind) -> String {
    let at = match (at_of(p, kind), p.percentage) {
        (Some(At::Page(n)), _) => format!("第 {n} 頁"),
        (_, Some(v)) => format!("{v:.0}%"),
        _ => "別的地方".into(),
    };
    format!("上次讀到{at}（剛才沒拿到）。關掉再打開這本就會接回去；這次翻的不會記")
}

/// 送得再多次也一樣的錯（金鑰過期的不算：等重新登入，那時整份會清掉）
fn hopeless(e: &ApiError) -> bool {
    !e.retryable() && !matches!(e, ApiError::Unauthorized)
}

/// 開書：上次讀到哪、頁面回報的位置怎麼存、要跟使用者說的一句。這台有還沒送的先送（後端比時間，回的就是最新的那筆）
pub fn open(
    api: &Client,
    cache: &BookCache,
    id: u64,
    kind: BookKind,
) -> (Option<At>, Keep, Option<String>) {
    let all = cache.places();
    let mut here = all.get(id);
    if let Some(p) = here.as_ref().filter(|x| x.state == State::Waiting) {
        match api.save_progress(id as i64, &p.progress) {
            Ok(now) => {
                all.settle(id, Some(&p.progress), sent(&now));
                return (at_of(&now, kind), Keep::Yes, None);
            }
            Err(e) if hopeless(&e) => {
                eprintln!("nook: 進度後端不收：{e}");
                all.settle(id, Some(&p.progress), None);
                here = None;
            }
            Err(e) => {
                eprintln!("nook: 進度還沒送成：{e}");
                return (at_of(&p.progress, kind), Keep::SkipFirst, None);
            }
        }
    }
    let was = here.as_ref().map(|x| &x.progress);
    match (read_to(api.get_progress(id as i64), kind), &here) {
        (Ok(Some(p)), _) => {
            all.settle(id, was, sent(&p));
            (at_of(&p, kind), Keep::Yes, None)
        }
        // 後端真的沒有：上次不確定的那段就是讀到的地方，之後翻頁照常送
        (Ok(None), Some(x)) if x.state == State::Unsure => {
            all.put(id, &x.progress, false);
            (at_of(&x.progress, kind), Keep::Yes, None)
        }
        (Ok(None), _) => (None, Keep::Yes, None),
        (Err(e), Some(x)) => {
            eprintln!("nook: 拿不到進度，用這台記的：{e}");
            let keep = match x.state {
                State::Unsure => Keep::Unsure,
                _ => Keep::SkipFirst,
            };
            (at_of(&x.progress, kind), keep, None)
        }
        (Err(e), None) => (
            None,
            Keep::Unsure,
            Some(format!("拿不到上次讀到哪，先從頭開：{e}")),
        ),
    }
}

/// 不是從書架接著讀，是去看某一段（出處、自己的劃線）：給 [`open`] 回的，回這次怎麼存、要說的一句。
/// 已經讀到別處就不記，不然看一下出處，讀到哪就被換掉；還沒讀過的，跳到的那頁不記（只看一眼不會排進「繼續閱讀」），接著往下翻才記。
/// `keep` 是 [`open`] 回的那個：不是 [`Keep::Yes`] 就是這次沒問到後端（用這台記的、或不知道），別台可能讀得更後面，也不記
pub fn peek(at: Option<&At>, keep: Keep) -> (Keep, Option<String>) {
    if keep == Keep::Yes && at.is_none_or(|a| *a == At::Page(1)) {
        return (Keep::SkipFirst, None);
    }
    let say = "這次是來看這一段的，不會改掉你原本讀到哪；從書架打開會回到原本那裡";
    (Keep::No, Some(say.into()))
}

/// 送一筆還沒送的。回一句話：後端有更前一次的位置，這次翻的不存（之後用 [`Keep::No`]）
pub fn send(api: &Client, cache: &BookCache, due: &Due) -> Result<Option<String>, ApiError> {
    let all = cache.places();
    let (id, x) = (due.id, &due.place);
    let p = &x.progress;
    if x.state == State::Unsure {
        let kind = kind_of(p);
        if let Some(there) = read_to(api.get_progress(id as i64), kind)? {
            // 這次翻的都不算：不比「中間又翻了頁」，直接換成後端那筆（登出清掉了就不放回去）
            let mut g = all.lock();
            if let Some(x) = g.get_mut(&id) {
                (x.progress, x.state) = (there.clone(), State::There);
                all.write(&g);
            }
            drop(g);
            return Ok(Some(words(&there, kind)));
        }
    }
    match api.save_progress(id as i64, p) {
        Ok(now) => {
            all.settle(id, Some(p), sent(&now));
            Ok(None)
        }
        Err(e) => {
            if hopeless(&e) {
                all.settle(id, Some(p), None);
            }
            Err(e)
        }
    }
}

/// 開 App、重新整理書架時：上次沒送成的補送。`but` 是正在讀的那本（它自己會送）；一本連不上就停，下次再送
pub fn catch_up(api: &Client, cache: &BookCache, but: Option<u64>) {
    let ids: Vec<u64> = (cache.places().lock().keys().copied())
        .filter(|id| Some(*id) != but)
        .collect();
    for due in ids.into_iter().filter_map(|id| cache.places().due(id)) {
        let id = due.id;
        match send(api, cache, &due) {
            Err(e) if !hopeless(&e) => return eprintln!("nook: 還有讀到哪沒送成：{e}"),
            Err(e) => eprintln!("nook: 書 {id} 的進度後端不收：{e}"),
            Ok(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tests::{client, reply, serve_many};

    fn cache(tag: &str) -> BookCache {
        let d = std::env::temp_dir().join(format!("nook-place-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        BookCache::open(d).unwrap()
    }

    #[test]
    fn 來看某一段的_不換掉原本讀到哪() {
        let (mut keep, say) = peek(Some(&At::Page(46)), Keep::Yes);
        assert!(!keep.take(false) && say.is_some());
        // 問不到原本讀到哪也不記；沒讀過的，跳到的那頁不記、往下翻才記
        assert_eq!(peek(None, Keep::Unsure).0, Keep::No);
        assert_eq!(peek(Some(&At::Page(1)), Keep::Yes), (Keep::SkipFirst, None));
        let (mut keep, say) = peek(None, Keep::Yes);
        assert_eq!(
            (keep.take(false), keep.take(false), say),
            (false, true, None)
        );
        // 只帶原句的連結：開書報一次、自己跳到那句再報一次，中間沒人翻，都不記；翻了才記
        let (mut keep, _) = peek(None, Keep::Yes);
        assert!(!keep.take(false) && !keep.take(true) && keep.take(false));
        // EPUB 開書那次晚到，跟跳過去的一起算
        let (mut keep, _) = peek(None, Keep::Yes);
        assert!(!keep.take(true) && !keep.take(true) && keep.take(false));
    }

    #[test]
    fn 來看某一段的_連不上後端_這台記在第一頁也不記() {
        for unsure in [true, false] {
            let c = cache(if unsure { "peek-unsure" } else { "peek-wait" });
            c.places().put(7, &page(1, "a"), unsure);
            let (at, keep, lost) = open(&offline(), &c, 7, BookKind::Pdf);
            assert_eq!((&at, &lost), (&Some(At::Page(1)), &None));
            assert_eq!(peek(at.as_ref(), keep).0, Keep::No, "{keep:?}");
        }
    }

    fn due(c: &BookCache) -> Due {
        c.places().due(7).unwrap()
    }

    fn page(n: u32, at: &str) -> Progress {
        Progress {
            updated_at: Some(at.into()),
            ..crate::reader::progress_of(&At::Page(n), None)
        }
    }

    /// 沒有人在聽的埠：連不上
    fn offline() -> Client {
        client("http://127.0.0.1:1")
    }

    fn ok(body: &str) -> Vec<u8> {
        reply(
            "200 OK",
            "Content-Type: application/json\r\n",
            body.as_bytes(),
        )
    }

    const NONE: &str = r#"{"location":null,"page":1}"#;
    const P200: &str = r#"{"location":"200","page":200,"percentage":40,"timestamp":"t"}"#;

    #[test]
    fn 離線讀的_關掉重開還在_連上先送再開() {
        let c = cache("offline");
        c.places().put(7, &page(30, "a"), false);
        assert!(send(&offline(), &c, &due(&c)).is_err());
        // App 關掉重開
        let c = BookCache::open(c.dir()).unwrap();
        assert!(c.places().due(7).is_some());
        let got = open(&offline(), &c, 7, BookKind::Pdf);
        assert_eq!(got, (Some(At::Page(30)), Keep::SkipFirst, None));
        // 連上：先送這台的，後端回它手上最新的那筆（別台讀到 55）
        let (base, h) = serve_many(vec![ok(r#"{"location":"55","page":55,"updated_at":"b"}"#)]);
        let got = open(&client(&base), &c, 7, BookKind::Pdf);
        assert_eq!(got, (Some(At::Page(55)), Keep::Yes, None));
        let req = h.join().unwrap().remove(0);
        assert!(
            req.starts_with("post ") && req.contains(r#""updated_at": "a""#),
            "{req}"
        );
        assert!(c.places().due(7).is_none());
        // 之後斷網：從最後知道的地方開
        let got = open(&offline(), &c, 7, BookKind::Pdf);
        assert_eq!(got.0, Some(At::Page(55)));
    }

    #[test]
    fn 不知道上次讀到哪_不蓋掉後端的() {
        let c = cache("unsure");
        let (at, mut keep, note) = open(&offline(), &c, 7, BookKind::Pdf);
        assert_eq!((at, keep), (None, Keep::Unsure));
        assert!(note.unwrap().contains("拿不到上次讀到哪"));
        assert!(keep.take(false));
        c.places().put(7, &page(2, "a"), true);
        // 連上了，後端有第 200 頁：不送，說一聲
        let (base, h) = serve_many(vec![ok(P200)]);
        let said = send(&client(&base), &c, &due(&c)).unwrap().unwrap();
        assert!(said.contains("第 200 頁"), "{said}");
        assert_eq!(h.join().unwrap().len(), 1);
        // 畫面收到之前又翻了一頁：不算
        c.places().put(7, &page(3, "b"), true);
        assert!(c.places().due(7).is_none());
        assert_eq!(
            open(&offline(), &c, 7, BookKind::Pdf).0,
            Some(At::Page(200))
        );
    }

    #[test]
    fn 不知道上次讀到哪_後端沒有就照常存() {
        let c = cache("fresh");
        c.places().put(7, &page(2, "a"), true);
        let (base, h) = serve_many(vec![ok(NONE), ok(r#"{"message":"ok"}"#)]);
        assert_eq!(send(&client(&base), &c, &due(&c)).unwrap(), None);
        assert!(h.join().unwrap()[1].starts_with("post "));
        // 存過了：畫面還以為不確定，也照常送
        c.places().put(7, &page(3, "b"), true);
        assert_eq!(c.places().get(7).unwrap().state, State::Waiting);
    }

    #[test]
    fn 送的途中又翻了頁_新的還是要送() {
        let c = cache("race");
        let old = page(3, "a");
        c.places().put(7, &old, false);
        c.places().put(7, &page(4, "b"), false);
        c.places().settle(7, Some(&old), sent(&old));
        assert!(c.places().due(7).is_some());
    }

    #[test]
    fn 補送_一本不收不擋別本_登出清掉() {
        let c = cache("catch");
        for id in [1, 2, 3] {
            c.places().put(id, &page(5, "a"), false);
        }
        let (base, h) = serve_many(vec![
            reply("404 Not Found", "", b"{}"),
            ok(r#"{"message":"ok"}"#),
        ]);
        catch_up(&client(&base), &c, Some(3));
        assert_eq!(h.join().unwrap().len(), 2);
        assert!(
            c.places().due(1).is_none()
                && c.places().due(2).is_none()
                && c.places().due(3).is_some()
        );
        // 設定頁清書不清這個；登出才清
        c.clear_but(None).unwrap();
        assert!(c.places().due(3).is_some());
        c.clear().unwrap();
        assert!(c.places().due(3).is_none());
        assert!(BookCache::open(c.dir()).unwrap().places().due(3).is_none());
    }
}
