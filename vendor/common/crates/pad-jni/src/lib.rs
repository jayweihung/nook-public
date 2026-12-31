//! Android 的手寫板（#1300）：每個對話一塊板（`key` 由 App 定，換人不會把板子帶過去）。
//! Kotlin 的 `org.quarktech.pad.PadCore` 寫和畫，App 自己的 JNI 送。
//!
//! 送出那一刻 Kotlin 拿 [`freeze`] 的號碼，App 背景 [`pack`] 出圖、上傳完叫 [`went`]；再送一次用同一個號碼，
//! 就是同一張。她寫回來的交給 [`wrote`]。登出、換帳號一定要叫 [`forget`]。全部只在記憶體，不寫檔、不寫 log。

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use common_chart::render::wire;
use common_pad::carry::{Carry, Frozen, Packed, Wrote};
use common_pad::{Ink, Pad, Tool};
use serde_json::Value;

mod bridge;

/// 凍結的最多留幾份：排著的、沒送成等著再送的用不到這麼多，舊的先丟
const COLD: usize = 8;

struct Side {
    pad: Pad,
    carry: Carry,
}

struct Cold {
    no: i64,
    key: String,
    ink: Frozen,
    /// 跟著問題送的那段，[`pack`] 過才有
    board: Option<Value>,
}

struct Desk {
    sides: BTreeMap<String, Side>,
    cold: Vec<Cold>,
    /// 發到第幾號：清掉也不重來，登出前拿的號碼不會指到別人的板子
    last: i64,
}

static DESK: Mutex<Desk> = Mutex::new(Desk {
    sides: BTreeMap::new(),
    cold: Vec::new(),
    last: 0,
});

fn desk() -> MutexGuard<'static, Desk> {
    DESK.lock().unwrap_or_else(|e| e.into_inner())
}

fn with<T>(key: &str, f: impl FnOnce(&mut Side) -> T) -> Option<T> {
    desk().sides.get_mut(key).map(f)
}

fn now_ms() -> u64 {
    let d = SystemTime::now().duration_since(UNIX_EPOCH);
    d.map_or(0, |d| d.as_millis() as u64)
}

/// 沒有這塊就開一塊新的，`id` 是新的那塊的（UUID）；有了就照舊
pub fn open(key: &str, id: &str) {
    let mut d = desk();
    d.sides.entry(key.into()).or_insert_with(|| Side {
        // 每塊板的筆劃代號都不一樣，跟別台同步才不會撞
        pad: Pad::new(id, &format!("p{}", id.split('-').next().unwrap_or(id))),
        carry: Carry::default(),
    });
}

/// 動那塊板（App 從 Rust 寫字：測試、示範）；沒開過是 None
pub fn pad<T>(key: &str, f: impl FnOnce(&mut Pad) -> T) -> Option<T> {
    with(key, |s| f(&mut s.pad))
}

/// 問出一句了：「這句不帶」只管那一句
pub fn asked(key: &str) {
    with(key, |s| s.carry.asked());
}

/// 他寫了還沒送過的
pub fn fresh(key: &str) -> bool {
    with(key, |s| s.carry.fresh(&s.pad)).unwrap_or(false)
}

/// 第 `no` 份跟著問出去了（`ok`）：沒再寫之前不算新的；沒送成就放開，讓他再按
pub fn told(no: i64, ok: bool) {
    let mut d = desk();
    let Some((key, ink)) =
        (d.cold.iter().find(|c| c.no == no)).map(|c| (c.key.clone(), c.ink.clone()))
    else {
        return;
    };
    if let Some(s) = d.sides.get_mut(&key) {
        match ok {
            true => s.carry.told(&ink),
            false => s.carry.untold(&ink),
        }
    }
}

/// 他按下送出、講完了：凍結這一刻的板子，回號碼；沒寫字、他關掉了是 0
pub fn freeze(key: &str) -> i64 {
    let mut d = desk();
    let Some(ink) = (d.sides.get(key)).and_then(|s| s.carry.freeze(&s.pad, now_ms())) else {
        return 0;
    };
    d.last += 1;
    let no = d.last;
    if d.cold.len() >= COLD {
        d.cold.remove(0);
    }
    d.cold.push(Cold {
        no,
        key: key.into(),
        ink,
        board: None,
    });
    no
}

/// 第 `no` 份；丟掉了是 None
pub fn frozen(no: i64) -> Option<Frozen> {
    (desk().cold.iter().find(|c| c.no == no)).map(|c| c.ink.clone())
}

/// 出圖，幾十毫秒：背景叫。`same` 有值就是傳過的那張，不用再傳
pub fn pack(no: i64) -> Option<Packed> {
    finish_pack(no, frozen(no)?.pack()?)
}

fn finish_pack(no: i64, p: Packed) -> Option<Packed> {
    // 出圖不持鎖，回來時可能已經撤權、換人或換成同名新板。舊號碼一律失效。
    desk().cold.iter_mut().find(|c| c.no == no)?.board = Some(p.board.clone());
    Some(p)
}

/// 跟著問題送的那段 `{id, crop, lines}`；[`pack`] 過才有
pub fn board(no: i64) -> Option<Value> {
    (desk().cold.iter().find(|c| c.no == no))?.board.clone()
}

/// 第 `no` 份傳好了（`rev` 是 [`Packed::revision`]）：再送一次、沒再改過的下一句都用這張
pub fn went(no: i64, rev: u64, id: i64) {
    let mut d = desk();
    let Some(c) = d.cold.iter_mut().find(|c| c.no == no) else {
        return;
    };
    c.ink.sent(id);
    let key = c.key.clone();
    if let Some(s) = d.sides.get_mut(&key) {
        s.carry.went(rev, id, now_ms());
    }
}

/// 第 `no` 份的圖後端找不到了：再送一次、下一句都重傳
pub fn lost(no: i64) {
    let mut d = desk();
    let Some(c) = d.cold.iter_mut().find(|c| c.no == no) else {
        return;
    };
    c.ink.lost();
    let key = c.key.clone();
    if let Some(s) = d.sides.get_mut(&key) {
        s.carry.lost();
    }
}

/// 她寫的回到那塊板上；回 true＝要重畫
pub fn wrote(w: &Wrote) -> bool {
    let mut d = desk();
    let mut on = false;
    // 每一塊都要看過，不能一找到就停
    for s in d.sides.values_mut() {
        on |= s.carry.wrote(&mut s.pad, w);
    }
    on
}

/// 一塊一塊給 [`common_pad::link::Link`]：`name` 把這裡的 key 換成兩台一樣的名字
pub fn each(name: impl Fn(&str) -> String, f: &mut dyn FnMut(&str, &mut Pad)) {
    for (key, s) in &mut desk().sides {
        f(&name(key), &mut s.pad);
    }
}

/// 對端失去權限：只丟這塊同步板，包含復原紀錄和凍結中的那幾份。
pub fn forget_board(key: &str) {
    let mut d = desk();
    d.sides.remove(key);
    d.cold.retain(|c| c.key != key);
}

/// 登出、換帳號、金鑰失效：板子、她寫的、還沒送的都丟掉
pub fn forget() {
    let mut d = desk();
    d.sides.clear();
    d.cold.clear();
}

/// 畫面用的顏色和大小；`still` 是寫好的（畫一次存成圖），不是就只有正在寫的那一筆
fn draw(key: &str, w: f64, ink: &Ink, dpr: f64, still: bool) -> Vec<u8> {
    let got = with(key, |s| {
        let p = if still {
            s.pad.still_prims(w, ink)
        } else {
            s.pad.live_prims(w, ink)
        };
        (p, s.pad.height(w))
    });
    let (prims, h) = got.unwrap_or_default();
    // 框給大一點：筆劃碰到邊的不要切掉
    wire::figure(&prims, &[], w, h.max(1.0) * 2.0, dpr)
}

fn tool(eraser: bool) -> Tool {
    if eraser {
        Tool::Eraser
    } else {
        Tool::Pen
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 板子是全域的：一個一個測
    static ONE: Mutex<()> = Mutex::new(());

    fn write(key: &str) {
        with(key, |s| {
            s.pad.down(10., 10., 0, 400., tool(false));
            s.pad.drag(80., 60., 16, 400.);
            s.pad.up();
        })
        .unwrap();
    }

    #[test]
    fn resend_uses_the_same_picture_and_board() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        forget();
        open("", "b1");
        assert_eq!(freeze(""), 0, "沒寫字");
        write("");
        let no = freeze("");
        let first = pack(no).unwrap();
        assert_eq!(first.same, None);
        // 送出之後又寫：那一份不變
        write("");
        assert_eq!(pack(no).unwrap().png, first.png);
        went(no, first.revision, 70);
        assert_eq!(pack(no).unwrap().same, Some(70));
        assert_eq!(board(no).unwrap()["id"], "b1");
        assert_eq!(pack(freeze("")).unwrap().same, None, "又寫過了");
        lost(no);
        assert_eq!(pack(no).unwrap().same, None, "後端找不到了就重傳");
    }

    /// 沒再改過的下一句用傳過的那張；後端說找不到了，下一句（新凍結的）也要重傳
    #[test]
    fn next_question_knows_what_happened_to_the_picture() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        forget();
        open("", "b1");
        write("");
        let no = freeze("");
        let rev = pack(no).unwrap().revision;
        went(no, rev, 70);
        assert_eq!(pack(freeze("")).unwrap().same, Some(70), "沒改過，不用再傳");
        lost(no);
        assert_eq!(pack(freeze("")).unwrap().same, None, "找不到了，要重傳");
    }

    /// 兩塊板寫的字，筆劃代號不能一樣；登出後同一個對話重開的也是
    #[test]
    fn strokes_are_named_after_their_board() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mut said = Vec::new();
        for id in ["0a1b2c3d-0000", "9f8e7d6c-0000"] {
            forget();
            open("", id);
            write("");
            let mut link = common_pad::link::Link::default();
            let mut boards = |f: &mut dyn FnMut(&str, &mut Pad)| each(|_| "natasha".into(), f);
            link.take(r#"{"type":"peers","others":1}"#, &mut boards);
            let hello = r#"{"type":"board","from":"z","n":1,"op":"hello"}"#;
            link.take(hello, &mut boards);
            link.beat(&mut boards);
            let whole: Value = serde_json::from_str(&link.beat(&mut boards).unwrap()).unwrap();
            assert_eq!(whole["id"], "natasha");
            said.push(whole["strokes"][0]["id"].clone());
        }
        assert_ne!(said[0], said[1]);
        forget();
    }

    #[test]
    fn each_person_has_their_own_board() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        forget();
        open("", "n");
        open("math", "m");
        write("");
        assert_eq!(freeze("math"), 0, "寫給 Natasha 的不會帶給老師");
        let w: Wrote = serde_json::from_value(json!({"id": "m", "marks": [
            {"kind": "circle", "x": 0.1, "y": 0.1, "w": 0.2, "h": 0.1}]}))
        .unwrap();
        assert!(wrote(&w));
        let ink = Ink { me: 0, her: 1 };
        let n = |k| with(k, |s| s.pad.prims(400., &ink).len()).unwrap();
        assert!(n("") > 0);
        assert_eq!(n("math"), 1, "只有她畫的圈");
        assert!(!wrote(&w), "同一份再來不用重畫");
        // 寫在排前面的那塊，後面還有別塊：照樣要說重畫
        let w: Wrote = serde_json::from_value(json!({"id": "n", "marks": [
            {"kind": "circle", "x": 0.1, "y": 0.1, "w": 0.2, "h": 0.1}]}))
        .unwrap();
        assert!(wrote(&w));
    }

    #[test]
    fn forget_board_drops_only_its_own_pending_ink() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        forget();
        for key in ["", "math"] {
            open(key, "board");
            write(key);
        }
        let (shared, other) = (freeze(""), freeze("math"));
        assert!(shared > 0 && other > 0);
        forget_board("");
        assert!(pad("", |_| ()).is_none() && frozen(shared).is_none());
        assert!(pad("math", |p| !p.is_empty()).unwrap() && frozen(other).is_some());
        open("", "new");
        went(shared, 1, 70);
        assert_eq!(freeze(""), 0);
    }

    #[test]
    fn reconnect_revoke_while_packing() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        forget();
        for key in ["", "math"] {
            open(key, "old");
            write(key);
        }
        let (no, other) = (freeze(""), freeze("math"));
        let old = frozen(no).unwrap();
        forget_board("");
        open("", "new");
        write("");
        let new = freeze("");
        assert!(finish_pack(no, old.pack().unwrap()).is_none());
        assert!(board(no).is_none() && pack(other).is_some() && pack(new).is_some());
        let late = frozen(new).unwrap();
        forget();
        assert!(finish_pack(new, late.pack().unwrap()).is_none());
    }

    /// 登出：板子、還沒送的、傳好了晚回來的都沒有
    #[test]
    fn forget_leaves_nothing() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        forget();
        open("", "b1");
        write("");
        let no = freeze("");
        forget();
        assert!(frozen(no).is_none() && pack(no).is_none() && board(no).is_none());
        went(no, 1, 70);
        open("", "b2");
        assert_eq!(freeze(""), 0);
        write("");
        assert!(freeze("") > no, "舊號碼不會指到新的板子");
        assert_eq!(pack(freeze("")).unwrap().same, None);
    }

    #[test]
    fn only_the_newest_few_are_kept() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        forget();
        open("", "b");
        write("");
        let all: Vec<i64> = (0..COLD + 1).map(|_| freeze("")).collect();
        assert!(frozen(all[0]).is_none() && all[1..].iter().all(|&n| frozen(n).is_some()));
    }
}
