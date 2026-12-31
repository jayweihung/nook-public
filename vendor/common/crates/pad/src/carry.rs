//! 這一句帶不帶板子（#1300）。三個 App 用同一份：板子開著、有寫字、他沒關掉才帶；
//! 沒改過的板子用上次上傳的那張，不重傳。上傳由 App 做。
//!
//! 送出那一刻 [`Carry::freeze`] 凍結一份，之後再寫的不算；背景 [`Frozen::pack`] 出圖和要送的那段
//! JSON。她回的整段（[`Wrote`]）交給 [`Carry::wrote`] 寫回板上。

use serde::Deserialize;
use serde_json::{json, Value};

use crate::{same_board, Area, Pad};

/// 上傳過的圖多久內還能再用：後端留 7 天，抓一天就夠一次對話用
const KEEP_MS: u64 = 24 * 3600 * 1000;

/// 跟著一塊板：送過沒有、這句帶不帶
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Carry {
    off: bool,
    /// 上次送的是哪一版、上傳後的 id、什麼時候
    sent: Option<(u64, i64, u64)>,
    /// 她上次寫的：同一份再來一次不動（他清掉了就不會又冒出來）
    wrote: Wrote,
    /// 上次問出去時帶的是哪一版：[`Carry::fresh`] 看有沒有再改
    told: Option<u64>,
}

/// 送出那一刻的板子：之後他再寫、清掉都不影響這份；再送一次用同一份
#[derive(Clone, Debug)]
pub struct Frozen {
    pad: Pad,
    same: Option<i64>,
}

/// 同一塊板、同一版就是同一份
impl PartialEq for Frozen {
    fn eq(&self, o: &Self) -> bool {
        (self.pad.id(), self.pad.revision()) == (o.pad.id(), o.pad.revision())
    }
}

/// 要送的
pub struct Packed {
    /// 沒改過：上次上傳的那張的 id，`png` 不用傳
    pub same: Option<i64>,
    /// 白底的圖
    pub png: Vec<u8>,
    /// 跟著問題送的那一段：`{id, crop, lines}`
    pub board: Value,
    /// 傳好了交給 [`Carry::went`]
    pub revision: u64,
}

impl Frozen {
    /// 出圖要幾十毫秒：放背景跑
    pub fn pack(&self) -> Option<Packed> {
        let e = self.pad.export()?;
        let area = |a: &Area| json!({"x": a.x, "y": a.y, "w": a.w, "h": a.h});
        let lines: Vec<Value> = e.lines.iter().take(MAX_LINES).map(area).collect();
        Some(Packed {
            same: self.same,
            board: json!({"id": self.pad.id(), "crop": area(&e.crop), "lines": lines}),
            png: e.png,
            revision: e.revision,
        })
    }

    /// 傳上去了：再送一次就用這張
    pub fn sent(&mut self, id: i64) {
        self.same = Some(id);
    }

    /// 後端說那張圖找不到了：他再按一次才重傳
    pub fn lost(&mut self) {
        self.same = None;
    }
}

/// 一次最多告訴她幾行在哪（後端的上限）
const MAX_LINES: usize = 60;

/// 她寫回來的一段：`{id, marks:[…]}`，當資料放著，交給 [`Carry::wrote`]。印出來只有幾個，沒有內容
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(transparent)]
pub struct Wrote(Value);

impl std::fmt::Debug for Wrote {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let n = self.0["marks"].as_array().map_or(0, Vec::len);
        write!(f, "Wrote({n})")
    }
}

impl Carry {
    /// 他關掉了：下一句不帶
    pub fn off(&self) -> bool {
        self.off
    }

    pub fn set_off(&mut self, off: bool) {
        self.off = off;
    }

    /// 這一句會不會帶；第一筆還沒寫完不算有寫
    pub fn goes(&self, pad: &Pad) -> bool {
        !self.off && !pad.written().is_empty()
    }

    /// 他按下送出、講完了：凍結這一刻的板子；沒寫字、他關掉了是 None
    pub fn freeze(&self, pad: &Pad, now_ms: u64) -> Option<Frozen> {
        let fresh = |&(rev, _, at): &(u64, i64, u64)| {
            rev == pad.revision() && now_ms.saturating_sub(at) < KEEP_MS
        };
        self.goes(pad).then(|| Frozen {
            pad: pad.clone(),
            same: self.sent.filter(fresh).map(|(_, id, _)| id),
        })
    }

    /// 問出一句了：「這句不帶」只管那一句
    pub fn asked(&mut self) {
        self.off = false;
    }

    /// 這一份跟著問出去了：按下去那一刻就叫，連按兩下才不會送兩次。先送的晚到不蓋掉比較新的
    pub fn told(&mut self, f: &Frozen) {
        self.told = self.told.max(Some(f.pad.revision()));
    }

    /// 這一份沒送成：放開，讓他再按
    pub fn untold(&mut self, f: &Frozen) {
        if self.told == Some(f.pad.revision()) {
            self.told = None;
        }
    }

    /// 他寫了還沒送過的：App 的「送給誰」那顆亮著。她寫回來的不算
    pub fn fresh(&self, pad: &Pad) -> bool {
        !pad.written().is_empty() && self.told != Some(pad.revision())
    }

    /// 她回的寫到板上；別塊板的、跟上次一樣的不動。回 true＝要重畫
    pub fn wrote(&mut self, pad: &mut Pad, w: &Wrote) -> bool {
        if w.0["id"] != pad.id() || *w == self.wrote {
            return false;
        }
        self.wrote = w.clone();
        let same = self.told == Some(pad.revision());
        pad.set_marks(&w.0["marks"]);
        if same {
            self.told = Some(pad.revision());
        }
        true
    }

    /// 上傳好了：`rev` 是 [`crate::Export::revision`]。同一塊板先送的晚回來，不蓋掉比較新的；
    /// 又用了同一張不重新算 24 小時
    pub fn went(&mut self, rev: u64, id: i64, now_ms: u64) {
        if self.sent.is_some_and(|(r, i, _)| (r, i) == (rev, id)) {
            return;
        }
        if self
            .sent
            .is_none_or(|(r, ..)| !same_board(r, rev) || r <= rev)
        {
            self.sent = Some((rev, id, now_ms));
        }
    }

    /// 後端說那張圖找不到了：下一句重傳
    pub fn lost(&mut self) {
        self.sent = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Tool;

    fn write(p: &mut Pad) {
        p.down(10., 10., 0, 400., Tool::Pen);
        p.drag(50., 40., 16, 400.);
        p.up();
    }

    #[test]
    fn blank_and_off_do_not_go() {
        let (mut p, mut c) = (Pad::new("b", "d"), Carry::default());
        assert!(c.freeze(&p, 0).is_none(), "沒寫字不帶");
        write(&mut p);
        c.set_off(true);
        assert!(c.freeze(&p, 0).is_none(), "他關掉了");
        c.asked();
        assert!(c.freeze(&p, 0).is_some(), "只管那一句");
        p.clear();
        assert!(c.freeze(&p, 0).is_none(), "清掉了");
    }

    /// 送過沒再寫就不算新的；她寫回來的不算他寫的
    #[test]
    fn fresh_until_told_and_again_after_he_writes() {
        let (mut p, mut c) = (Pad::new("b", "d"), Carry::default());
        assert!(!c.fresh(&p), "空的沒得送");
        write(&mut p);
        assert!(c.fresh(&p));
        c.told(&c.freeze(&p, 0).unwrap());
        assert!(!c.fresh(&p), "送過了");
        let hers =
            json!({"id": "b", "marks": [{"kind": "text", "text": "對", "x": 0.1, "y": 0.1}]});
        assert!(c.wrote(&mut p, &Wrote(hers)));
        assert!(!c.fresh(&p), "只多了她寫的");
        let old = c.freeze(&p, 0).unwrap();
        c.told(&old);
        write(&mut p);
        assert!(c.fresh(&p), "他又寫了");
        let new = c.freeze(&p, 0).unwrap();
        c.told(&new);
        c.told(&old);
        c.untold(&old);
        assert!(!c.fresh(&p), "先送的晚到，不動新的");
        c.untold(&new);
        assert!(c.fresh(&p), "沒送成，再按一次");
    }

    /// 邊寫邊講話：講完時筆還沒提
    #[test]
    fn a_stroke_still_being_written_waits_for_the_next_ask() {
        let (mut p, mut c) = (Pad::new("b", "d"), Carry::default());
        p.down(10., 10., 0, 400., Tool::Pen);
        p.drag(50., 40., 16, 400.);
        assert!(c.freeze(&p, 0).is_none(), "第一筆還沒寫完，沒有圖可以送");
        p.up();
        p.down(80., 10., 32, 400., Tool::Pen);
        let half = c.freeze(&p, 0).unwrap().pack().unwrap();
        c.went(half.revision, 7, 0);
        p.drag(90., 40., 48, 400.);
        p.up();
        let whole = c.freeze(&p, 1).unwrap().pack().unwrap();
        assert_eq!(whole.same, None, "寫完了就不是剛那張");
        assert_ne!(whole.png, half.png);
    }

    #[test]
    fn same_board_is_not_sent_twice() {
        let (mut p, mut c) = (Pad::new("b", "d"), Carry::default());
        let same = |c: &Carry, p: &Pad, t| c.freeze(p, t).unwrap().pack().unwrap().same;
        write(&mut p);
        let first = c.freeze(&p, 0).unwrap().pack().unwrap();
        assert_eq!(first.same, None);
        c.went(first.revision, 7, 1000);
        assert_eq!(same(&c, &p, 2000), Some(7));
        c.went(first.revision, 7, 5000);
        assert_eq!(
            same(&c, &p, 1000 + KEEP_MS),
            None,
            "從上傳那時算，那張可能清掉了"
        );
        write(&mut p);
        assert_eq!(same(&c, &p, 2000), None, "又寫了");
        c.went(p.revision(), 9, 3000);
        c.went(first.revision, 7, 3500);
        assert_eq!(same(&c, &p, 4000), Some(9), "先送的晚回來不蓋掉新的");
    }

    /// 換一塊板、存檔再讀回來：都不是上次那張圖
    #[test]
    fn a_picture_belongs_to_one_board() {
        let same = |c: &Carry, p: &Pad| c.freeze(p, 1).unwrap().pack().unwrap().same;
        let (mut a, mut b, mut c) = (Pad::new("a", "d"), Pad::new("b", "d"), Carry::default());
        write(&mut a);
        write(&mut b);
        c.went(b.revision(), 8, 0);
        c.went(a.revision(), 7, 0);
        assert_eq!(same(&c, &b), None, "A 的圖晚回來，不算到 B");
        c.went(b.revision(), 8, 0);
        assert_eq!((same(&c, &b), same(&c, &a)), (Some(8), None));
        let mut a = Pad::load(&a.save(), "d").unwrap();
        c.went(a.revision(), 9, 0);
        write(&mut a);
        let a = Pad::load(&a.save(), "d").unwrap();
        assert_eq!(same(&c, &a), None, "讀回來的多一筆");
    }

    #[test]
    fn a_lost_picture_goes_again() {
        let (mut p, mut c) = (Pad::new("b", "d"), Carry::default());
        write(&mut p);
        c.went(p.revision(), 7, 0);
        let mut f = c.freeze(&p, 1).unwrap();
        assert_eq!(f.pack().unwrap().same, Some(7));
        c.lost();
        f.lost();
        assert_eq!(f.pack().unwrap().same, None);
        assert_eq!(c.freeze(&p, 1).unwrap().pack().unwrap().same, None);
    }

    /// 後端的框要大於 0，不能超出板子
    #[test]
    fn flat_upright_and_dot_all_have_a_box() {
        for (name, from, to) in [
            ("點", (400., 0.), (400., 0.)),
            ("減號", (10., 50.), (60., 50.)),
            ("1", (10., 10.), (10., 60.)),
        ] {
            let mut p = Pad::new("b", "d");
            p.down(from.0, from.1, 0, 400., Tool::Pen);
            p.drag(to.0, to.1, 16, 400.);
            p.up();
            let b = Carry::default()
                .freeze(&p, 0)
                .unwrap()
                .pack()
                .unwrap()
                .board;
            let lines = b["lines"].as_array().unwrap();
            assert_eq!(lines.len(), 1, "{name}");
            let n = |k: &str| lines[0][k].as_f64().unwrap();
            assert!(n("w") > 0. && n("h") > 0., "{name}：{b}");
            assert!(
                n("x") >= 0. && n("x") + n("w") <= 1. && n("y") >= 0.,
                "{name}：{b}"
            );
            let (x, y) = (from.0 / 400., from.1 / 400.);
            assert!(
                n("x") <= x && x <= n("x") + n("w") && n("y") <= y,
                "{name}：{b}"
            );
        }
    }

    #[test]
    fn frozen_board_stays_as_it_was_sent() {
        let (mut p, c) = (Pad::new("b", "d"), Carry::default());
        write(&mut p);
        let mut f = c.freeze(&p, 0).unwrap();
        let was = f.pack().unwrap();
        p.clear();
        let again = f.pack().unwrap();
        assert_eq!((again.png, &again.board), (was.png, &was.board));
        assert_eq!(was.board["id"], "b");
        assert_eq!(was.board["lines"].as_array().unwrap().len(), 1);
        for k in ["x", "y", "w", "h"] {
            assert!(was.board["crop"][k].is_f64(), "{k}");
        }
        f.sent(5);
        assert_eq!(f.pack().unwrap().same, Some(5));
        assert!(!format!("{f:?}").contains("10.0"), "印出來沒有筆劃：{f:?}");
    }

    /// 後端回的那段照原樣：s 是字高
    #[test]
    fn her_writing_lands_once_on_the_right_board() {
        let (mut p, mut c) = (Pad::new("b", "d"), Carry::default());
        let w = |id: &str| -> Wrote {
            serde_json::from_value(json!({"id": id, "marks": [
                {"kind": "circle", "x": 0.1, "y": 0.1, "w": 0.2, "h": 0.1},
                {"kind": "tex", "x": 0.1, "y": 0.3, "s": 0.05, "tex": "x=1"},
                {"kind": "text", "x": 0.1, "y": 0.5, "s": 0.05, "text": "少一個負號"},
            ]}))
            .unwrap()
        };
        assert!(!c.wrote(&mut p, &w("other")), "別塊板的");
        assert!(c.wrote(&mut p, &w("b")));
        let ink = crate::Ink { me: 0, her: 0xff };
        assert!(p.prims(400., &ink).len() >= 3, "三個都畫得出來");
        p.clear_marks();
        assert!(
            !c.wrote(&mut p, &w("b")),
            "同一份再來：他清掉的不會又冒出來"
        );
        assert!(p.prims(400., &ink).is_empty());
        assert_eq!(format!("{:?}", w("b")), "Wrote(3)");
    }
}
