//! 跟 Natasha 談完，把整理好的草稿交給一格去做（#1303）。電腦和手機同一張卡、同樣的字：畫面只照 [`Card::view`] 畫。
//! 開任務要他自己按「要做」；說的、打的都不算。他按之前看得到的，就是接的人會讀到的那一份：
//! 內容照原文給，不排版：排版後看不見的字，接的人一樣讀得到。

use crate::api::{check_detail, hurry, ApiError, Client, Result, BRISK};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::Duration;

/// 說一句時告訴後端：這個 App 看得到草稿、按得了
pub(crate) const CAN: &str = "draft";
/// 勾了圖才寫
pub const KEPT: &str = "勾了的圖會留在任務卡上，接的格看得到，不會 7 天後刪掉";
/// 先列幾樣，其他的收成一行；會送出去的一定列出來
const FIRST: usize = 4;
const CHANGED: &str = "草稿變了，看一下再按";
/// 畫面寫好的字：電腦和手機同一份
pub const DO: &str = "要做";
pub const NO: &str = "先不要";
const SENDING: &str = "送出中…";
const GONE: &str = "你選的那一格現在派不出去，再選一次";

/// 附上的一樣。[`PartialEq`]：改版後內容不同就是另一樣，他之前勾的不算
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Attach {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub title: String,
    /// doc 的字數
    #[serde(default)]
    pub size: u64,
    /// 沒動過時送不送；圖都是 false
    #[serde(default)]
    pub on: bool,
    /// doc 的全文
    #[serde(default)]
    pub text: String,
    /// 圖的編號（[`Client::picture`]）
    #[serde(default)]
    pub image: Option<i64>,
    /// 正在看的：編號和位置
    #[serde(default, rename = "ref")]
    pub at: serde_json::Value,
}

impl Attach {
    /// 圖要他自己勾，後端說預設要送也不算
    fn starts_on(&self) -> bool {
        self.on && self.kind != "image"
    }

    /// 名字下面那行小字
    fn note(&self, on: bool) -> String {
        let n = |k: &str| self.at.get(k).and_then(serde_json::Value::as_i64);
        let (what, spot) = match self.kind.as_str() {
            "doc" => return format!("{} 字，按一下看全文", grouped(self.size)),
            "image" if on => return "會一起送".into(),
            "image" => return "沒勾，不送".into(),
            "book" => ("正在看的書", n("page").map(|p| format!("第 {p} 頁"))),
            "media" => ("正在看的影音", n("position_ms").map(crate::media::clock)),
            "wiki" => ("正在看的 Wiki", None),
            "chip" => ("正在看的晶片", n("line").map(|l| format!("第 {l} 行"))),
            "lesson" => ("正在上的課", None),
            _ => ("正在看的", None),
        };
        [Some(what.to_owned()), spot]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("，")
    }
}

/// 三位一撇
fn grouped(n: u64) -> String {
    let s = n.to_string();
    let head = s.len() % 3;
    let cut = |i: usize| i > 0 && i % 3 == head;
    s.char_indices().fold(String::new(), |mut o, (i, c)| {
        if cut(i) {
            o.push(',');
        }
        o.push(c);
        o
    })
}

/// 可以派的一格
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub at: String,
    pub name: String,
    /// 管什麼
    #[serde(default)]
    pub what: String,
}

/// 卡上「派給」那一列
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct To {
    /// 現在派給誰；她沒挑到是「還沒選」
    pub name: String,
    /// 為什麼是它、它管什麼
    pub why: Option<String>,
    /// 右邊那顆：換人、收起；沒得換是 null
    pub act: Option<&'static str>,
    /// 開著的名單，現在這一格不列
    pub list: Vec<Choice>,
}

/// 這一串裡最新的那張草稿（[`crate::natasha::Chat::draft`]）
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Draft {
    pub id: String,
    pub rev: i64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub bounds: String,
    #[serde(default)]
    pub check: String,
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub to_name: String,
    /// 她為什麼派給這一格
    #[serde(default)]
    pub to_why: Option<String>,
    /// 還可以換成哪幾格；舊的後端沒有
    #[serde(default)]
    pub choices: Vec<Choice>,
    /// 「to」：只差派給誰，他選了就能按
    #[serde(default)]
    pub needs: Option<String>,
    /// open、pressed、opened、declined、failed、expired、done、returned
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub attach: Vec<Attach>,
    #[serde(default)]
    pub can_press: bool,
    /// 現在不能按的原因
    #[serde(default)]
    pub why: Option<String>,
    /// 沒開成的原因
    #[serde(default)]
    pub note: Option<String>,
}

impl Draft {
    /// 還沒交出去：他按得了，或她還在改
    fn asks(&self) -> bool {
        matches!(self.state.as_str(), "open" | "failed" | "expired")
    }
}

/// 按了之後後端回的：收下了，或草稿已經不是他看的那一版
#[derive(Debug, Clone, PartialEq)]
pub enum Pressed {
    Took(Draft),
    Changed(Draft),
}

#[derive(Deserialize)]
struct Got {
    draft: Draft,
}

/// 畫面上的那張卡：草稿、他拿掉和勾了哪些、按到哪
#[derive(Debug, Clone, Default)]
pub struct Card {
    draft: Option<Draft>,
    /// 跟預設相反的那幾樣
    flipped: HashSet<String>,
    /// 按了，還沒回
    sending: bool,
    /// 送了、回應沒收到：可能已經開了，去問一次
    unsure: bool,
    /// 這次按沒成的原因、「草稿變了」
    note: Option<String>,
    /// 他換了派給誰
    to: Option<String>,
    /// 他換的那格從名單上不見了：不能自己換回她挑的，等他再選
    gone: bool,
    /// 名單開著
    choosing: bool,
    /// 展開超過四樣的
    all: bool,
    /// 正在看全文的那一份
    reading: bool,
    /// 按過幾次、換過幾次：在那之前就去問的回應，晚到了不算
    turn: u64,
}

/// 附上的一列
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Row {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub note: String,
    pub on: bool,
    /// 右邊那顆：拿掉、放回；圖是勾、不送
    pub act: &'static str,
    pub image: Option<i64>,
}

/// 給畫面照著畫的一整張
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct View {
    /// 畫面上這份是哪一張的第幾版：按的時候原樣交給 [`Card::press`]
    pub seen: String,
    pub title: String,
    /// 欄名和內容，沒談到的不列
    pub fields: Vec<(&'static str, String)>,
    pub to: To,
    pub rows: Vec<Row>,
    /// 「還有 2 樣」；都列出來了是 null
    pub more: Option<String>,
    /// 勾了圖才有
    pub kept: Option<&'static str>,
    /// 按鈕上面那句：不能按、沒開成、變了
    pub why: Option<String>,
    pub can: bool,
    /// 按鈕旁邊那句：派給誰；按了、還沒回就寫在送
    pub beside: Option<String>,
    /// 按了、還沒開好：整張收成這一行，其他都不畫
    pub folded: Option<String>,
    /// 她整理的那份的全文（標題、幾個字、字）；沒有在看是 null
    pub reading: Option<(String, String, String)>,
}

impl Card {
    /// 去問草稿之前拿，回來時一起交給 [`Card::take`]
    pub fn turn(&self) -> u64 {
        self.turn
    }

    /// 後端回的那張。問的那時還沒按、按了才回來的不收。回 true：做到哪變了（對話裡多一則結果）
    pub fn take(&mut self, new: Option<Draft>, turn: u64) -> bool {
        if turn != self.turn || self.sending {
            return false;
        }
        self.unsure = false;
        let state = |d: &Option<Draft>| d.as_ref().map(|d| (d.id.clone(), d.state.clone()));
        let was = state(&self.draft);
        self.put(new);
        was.is_some() && was != state(&self.draft)
    }

    /// 換上這張；內容一樣的才留著他拿掉、勾了的
    fn put(&mut self, new: Option<Draft>) {
        let of = |d: &Option<Draft>| d.as_ref().map(|d| (d.id.clone(), d.rev, d.state.clone()));
        let (was, now) = (of(&self.draft), of(&new));
        if was != now {
            self.note = None;
        }
        if was.map(|w| w.0) != now.map(|n| n.0) {
            self.flipped.clear();
            self.all = false;
            (self.to, self.gone, self.choosing) = (None, false, false);
        }
        let old = std::mem::replace(&mut self.draft, new);
        let (old, new) = (old.unwrap_or_default(), self.draft.as_ref());
        // 她改版換了人就照她新的
        if new.is_none_or(|d| d.to != old.to) {
            (self.to, self.gone) = (None, false);
        }
        let here = |at: &String| new.is_some_and(|d| d.choices.iter().any(|c| c.at == *at));
        if self.to.as_ref().is_some_and(|at| !here(at)) {
            (self.to, self.gone) = (None, true);
        }
        let new = new.map(|d| d.attach.as_slice()).unwrap_or_default();
        self.flipped
            .retain(|id| old.attach.iter().any(|a| a.id == *id && new.contains(a)));
        self.reading &= new
            .iter()
            .any(|a| a.kind == "doc" && old.attach.contains(a));
    }

    fn on(&self, a: &Attach) -> bool {
        a.starts_on() != self.flipped.contains(&a.id)
    }

    /// 拿掉、放回、勾圖
    pub fn flip(&mut self, id: &str) {
        let here = |d: &Draft| d.asks() && d.attach.iter().any(|a| a.id == id);
        if self.sending || !self.draft.as_ref().is_some_and(here) {
            return;
        }
        if !self.flipped.remove(id) {
            self.flipped.insert(id.to_owned());
        }
    }

    /// 按「換人」「收起」
    pub fn choose(&mut self) {
        self.choosing = !self.choosing;
    }

    /// 名單上按了這一格
    pub fn give(&mut self, at: &str) {
        let here = |d: &Draft| d.asks() && d.choices.iter().any(|c| c.at == at);
        if self.sending || !self.draft.as_ref().is_some_and(here) {
            return;
        }
        let hers = self.draft.as_ref().is_some_and(|d| d.to == at);
        self.to = (!hers).then(|| at.to_owned());
        (self.gone, self.choosing) = (false, false);
    }

    /// 按得了：後端說可以，或只差派給誰、他選了
    fn can(&self, d: &Draft) -> bool {
        !self.gone && (d.can_press || d.needs.as_deref() == Some("to") && self.to.is_some())
    }

    /// 畫面上這份是哪一張、第幾版、派給誰（換人版次不變）
    fn seen(&self, d: &Draft) -> String {
        format!("{}/{}/{}", d.id, d.rev, self.at(d))
    }

    /// 畫面上寫的那一格；還沒選是空的
    fn at<'a>(&'a self, d: &'a Draft) -> &'a str {
        if self.gone {
            return "";
        }
        self.to.as_deref().unwrap_or(&d.to)
    }

    /// 按了「還有 N 樣」
    pub fn show_all(&mut self) {
        self.all = true;
    }

    /// 打開、關掉全文
    pub fn read(&mut self, open: bool) {
        self.reading = open && self.doc().is_some();
    }

    fn doc(&self) -> Option<&Attach> {
        let d = self.draft.as_ref()?;
        d.attach
            .iter()
            .find(|a| a.kind == "doc" && !a.text.is_empty())
    }

    /// 他按了。回要送的那份；正在送、現在不能按是 None。`make`：做不做，只從畫面上那兩顆鈕來；
    /// `seen`：他按的那份（[`View::seen`]）。新的一版剛到、畫面還沒換上的那一下不算
    pub fn press(&mut self, make: bool, seen: &str) -> Option<Press> {
        let d = self.draft.as_ref().filter(|d| d.asks())?;
        if self.sending || (make && !self.can(d)) {
            return None;
        }
        if self.seen(d) != seen {
            self.note = Some(CHANGED.into());
            return None;
        }
        let keep = d.attach.iter().filter(|a| self.on(a));
        let press = Press {
            id: d.id.clone(),
            rev: d.rev,
            make,
            keep: keep.map(|a| a.id.clone()).collect(),
            // 他換過人草稿的版次不變：每次都帶畫面上這個，別台換過也不會送到別的格
            to: (make && !d.choices.is_empty() && !self.at(d).is_empty())
                .then(|| self.at(d).to_owned()),
        };
        self.sending = true;
        self.note = None;
        self.turn += 1;
        Some(press)
    }

    /// 按了之後回來的。沒送到的留著原本的勾，他再按一次；後端同一張只開一次
    pub fn pressed(&mut self, got: std::result::Result<Pressed, String>) {
        self.sending = false;
        self.turn += 1;
        match got {
            Ok(Pressed::Took(d)) => self.put(Some(d)),
            Ok(Pressed::Changed(d)) => {
                // 同一版也會被退：這時候派不出去、勾的圖過期了，原因在草稿上
                let other = |a: &Draft| (&a.id, a.rev) != (&d.id, d.rev) || d.can_press;
                let other = self.draft.as_ref().is_none_or(other);
                self.put(Some(d));
                self.note = other.then(|| CHANGED.into());
            }
            Err(why) => (self.note, self.unsure) = (Some(why), true),
        }
    }

    /// 她還沒開口、他看得到這張的時候，隔多久再問一次後端：按了不知道有沒有收到、等開、開了等結果、派不出去等名單
    pub fn again(&self) -> Option<Duration> {
        let d = self.draft.as_ref().filter(|_| !self.sending)?;
        let secs = match d.state.as_str() {
            "pressed" => 4,
            "opened" => 60,
            _ if self.unsure => 4,
            _ if d.asks() && (!d.can_press || self.gone) => 30,
            _ => return None,
        };
        Some(Duration::from_secs(secs))
    }

    /// 他拿掉或勾了東西、正在看全文、在送：重開 App 就沒了
    pub fn half(&self) -> bool {
        self.sending || !self.flipped.is_empty() || self.to.is_some() || self.reading
    }

    /// 沒有草稿、按了先不要的不畫。開好了、有結果的也不畫：對話裡有那一行了
    pub fn view(&self) -> Option<View> {
        let d = self.draft.as_ref();
        let d = d.filter(|d| d.asks() || d.state == "pressed")?;
        let picked = |at: &str| d.choices.iter().find(|c| c.at == at);
        let mine = self.to.as_deref().and_then(picked);
        let to = match (mine, d.to_name.trim()) {
            _ if self.gone => "",
            (Some(c), _) => c.name.as_str(),
            (_, "") => d.to.as_str(),
            (_, name) => name,
        };
        let some = |s: &str| (!s.trim().is_empty()).then(|| s.to_owned());
        let what = |c: &Choice| some(&c.what);
        let why = match mine {
            _ if self.gone => None,
            Some(c) => Some(what(c).map_or("你選的".into(), |w| format!("你選的・{w}"))),
            None => (d.to_why.as_deref().and_then(some)).or_else(|| picked(&d.to).and_then(what)),
        };
        // 她沒挑到：名單直接開著，不用他找
        let open = self.choosing || to.is_empty();
        let now = self.at(d);
        let others: Vec<_> = (d.choices.iter().filter(|c| c.at != now).cloned()).collect();
        let given = To {
            name: if to.is_empty() { "還沒選" } else { to }.into(),
            why,
            act: (!others.is_empty() && !to.is_empty()).then_some(if open {
                "收起"
            } else {
                "換人"
            }),
            list: if open { others } else { vec![] },
        };
        let folded = (!d.asks()).then(|| format!("交給 {to} 了，等著開任務"));
        let shown = |(i, a): &(usize, &Attach)| self.all || *i < FIRST || self.on(a);
        let rows = d.attach.iter().enumerate().filter(shown).map(|(_, a)| {
            let on = self.on(a);
            Row {
                id: a.id.clone(),
                kind: a.kind.clone(),
                title: a.title.clone(),
                note: a.note(on),
                on,
                act: match (a.kind.as_str(), on) {
                    ("image", true) => "不送",
                    ("image", false) => "一起送",
                    (_, true) => "拿掉",
                    (_, false) => "放回",
                },
                image: a.image,
            }
        });
        let rows: Vec<_> = rows.collect();
        let rest = d.attach.len() - rows.len();
        let field = |k, v: &str| (!v.trim().is_empty()).then(|| (k, v.to_owned()));
        let sends_image = d.attach.iter().any(|a| a.kind == "image" && self.on(a));
        let blocked = d.why.clone().filter(|_| !self.can(d));
        let gone = (self.gone && d.asks()).then(|| GONE.to_owned());
        Some(View {
            seen: self.seen(d),
            title: d.title.clone(),
            fields: [
                field("目標", &d.goal),
                field("邊界", &d.bounds),
                field("驗收方式", &d.check),
            ]
            .into_iter()
            .flatten()
            .collect(),
            to: given,
            rows,
            more: (rest > 0).then(|| format!("還有 {rest} 樣")),
            kept: sends_image.then_some(KEPT),
            why: (gone.or_else(|| self.note.clone()))
                .or(blocked)
                .or_else(|| d.note.clone()),
            can: self.can(d) && !self.sending,
            beside: if self.sending {
                Some(SENDING.into())
            } else {
                (!to.is_empty()).then(|| format!("派給 {to}"))
            },
            folded,
            reading: self.doc().filter(|_| self.reading).map(|a| {
                let size = format!("{} 字，接的格讀到的就是這份", grouped(a.size));
                (a.title.clone(), size, a.text.clone())
            }),
        })
    }

    /// 要先拿縮圖的
    pub fn images(&self) -> impl Iterator<Item = i64> + '_ {
        let d = self.draft.as_ref().filter(|d| d.asks());
        d.into_iter()
            .flat_map(|d| d.attach.iter().filter_map(|a| a.image))
    }
}

/// 他按下去那一刻的：哪一張、第幾版、留下哪些
#[derive(Debug, Clone, PartialEq)]
pub struct Press {
    id: String,
    rev: i64,
    make: bool,
    keep: Vec<String>,
    /// 畫面上那一格；後端還沒有名單（舊的）、按「先不要」就不帶
    to: Option<String>,
}

impl Client {
    /// 送出他按的。同一張送兩次後端只收一次，回應掉了可以再送
    pub fn press_draft(&self, p: &Press) -> Result<Pressed> {
        let ok =
            |s: &str| (1..=10).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphanumeric());
        if !ok(&p.id) {
            return Err(ApiError::Parse("這張草稿讀不懂，請她重新整理一張".into()));
        }
        let path = format!("/knowledge/agents/chief/draft/{}/press", p.id);
        let mut body = serde_json::json!({ "rev": p.rev, "do": p.make, "keep": p.keep });
        if let Some(to) = &p.to {
            body["to"] = to.as_str().into();
        }
        let auth = self.bearer()?;
        self.brisk(BRISK, |agent, wait| {
            let req = agent.post(self.url(&path)).header("Authorization", &auth);
            let mut r = hurry(req, wait).send_json(&body)?;
            // 409 帶著現在那一張：換上去請他再看
            if r.status().as_u16() == 409 {
                let got: Got = r.body_mut().read_json()?;
                return Ok(Pressed::Changed(got.draft));
            }
            let got: Got = check_detail(r)?.body_mut().read_json()?;
            Ok(Pressed::Took(got.draft))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tests::{client, reply, serve_many};
    use serde_json::{json, Value};

    fn raw() -> Value {
        json!({"id": "d7", "rev": 2, "title": "手寫板的筆觸", "goal": "寫起來跟手", "bounds": "不改送出", "check": "真手機寫三行",
            "to": "pc/figures", "to_name": "Nook 圖形", "task": null, "state": "open", "way": "task", "can_press": true, "why": null, "note": null,
            "attach": [
                {"id": "doc", "kind": "doc", "title": "整理", "text": "# 要改的\n<b>x</b> $\\phantom{看不見}$", "size": 1240, "on": true},
                {"id": "s1", "kind": "book", "title": "微積分", "ref": {"id": 3, "page": 12}, "size": 0, "on": true},
                {"id": "s2", "kind": "media", "title": "第一集", "ref": {"id": "v", "position_ms": 200000}, "size": 0, "on": true},
                {"id": "i40", "kind": "image", "title": "手寫板", "image": 40, "size": 1, "on": true},
                {"id": "i41", "kind": "image", "title": "你附的圖", "image": 41, "size": 1, "on": false}]})
    }

    /// 按畫面上現在這份
    fn press(c: &mut Card, make: bool) -> Option<Press> {
        let seen = c.view()?.seen;
        c.press(make, &seen)
    }

    fn draft(change: impl FnOnce(&mut Value)) -> Draft {
        let mut v = raw();
        change(&mut v);
        serde_json::from_value(v).unwrap()
    }

    fn card() -> Card {
        let mut c = Card::default();
        c.take(Some(draft(|_| ())), 0);
        c
    }

    /// 他按之前看得到接的人會讀到的全部：三欄、派給誰、附了哪些、整理的那份照原文（排版後看不見的字也在）
    #[test]
    fn 按之前看得到全部() {
        let mut c = card();
        let v = c.view().unwrap();
        assert_eq!(
            v.fields,
            [
                ("目標", "寫起來跟手".to_owned()),
                ("邊界", "不改送出".into()),
                ("驗收方式", "真手機寫三行".into()),
            ]
        );
        assert_eq!(
            (v.to.name.as_str(), v.to.act),
            ("Nook 圖形", None),
            "舊的後端沒有名單"
        );
        let notes: Vec<_> = v.rows.iter().map(|r| r.note.as_str()).collect();
        assert_eq!(
            notes,
            [
                "1,240 字，按一下看全文",
                "正在看的書，第 12 頁",
                "正在看的影音，3:20",
                "沒勾，不送"
            ]
        );
        assert_eq!(v.more.as_deref(), Some("還有 1 樣"));
        assert_eq!((v.can, v.reading), (true, None));
        c.show_all();
        c.read(true);
        let v = c.view().unwrap();
        assert_eq!((v.rows.len(), v.more), (5, None));
        let (title, size, text) = v.reading.unwrap();
        assert_eq!(
            (title.as_str(), size.as_str()),
            ("整理", "1,240 字，接的格讀到的就是這份")
        );
        assert!(
            text.contains("<b>x</b>") && text.contains("\\phantom{看不見}"),
            "{text}"
        );
    }

    /// 站長 12/31：「希望ai幫我判斷」。她挑好的寫得出為什麼，他不用選；要換才換
    #[test]
    fn 派給誰她先挑好_他換了才送() {
        let list = json!([{"at": "pc/figures", "name": "Nook 圖形", "what": "畫圖表和人物"},
            {"at": "pc/app", "name": "Nook 前端", "what": "App 的畫面和聲音"}]);
        let with = |f: &dyn Fn(&mut Value)| {
            draft(|v| {
                v["choices"] = list.clone();
                f(v)
            })
        };
        let mut c = Card::default();
        c.take(Some(with(&|v| v["to_why"] = json!("這是筆觸的事"))), 0);
        let to = c.view().unwrap().to;
        assert_eq!(
            (to.why.as_deref(), to.act),
            (Some("這是筆觸的事"), Some("換人"))
        );
        assert!(to.list.is_empty() && c.view().unwrap().can);
        let sent = press(&mut c.clone(), true).unwrap().to;
        assert_eq!(sent.as_deref(), Some("pc/figures"), "沒換也帶畫面上那個");
        c.choose();
        let names = |c: &Card| -> Vec<_> {
            let l = c.view().unwrap().to.list;
            l.into_iter().map(|x| x.at).collect()
        };
        assert_eq!(names(&c), ["pc/app"], "現在這一格不列");
        c.give("root/x");
        assert!(c.to.is_none(), "名單外的不收");
        c.give("pc/app");
        let to = c.view().unwrap().to;
        assert_eq!(
            (&*to.name, to.why.as_deref()),
            ("Nook 前端", Some("你選的・App 的畫面和聲音"))
        );
        assert!(c.half() && names(&c).is_empty());
        assert_eq!(
            press(&mut c.clone(), false).unwrap().to,
            None,
            "先不要就不帶"
        );
        assert_eq!(press(&mut c, true).unwrap().to.as_deref(), Some("pc/app"));
        // 她改版換了人：照她新的
        let mut c = Card::default();
        c.take(Some(with(&|_| ())), 0);
        c.give("pc/app");
        c.take(
            Some(with(&|v| (v["rev"], v["to"]) = (json!(3), json!("pc/new")))),
            0,
        );
        assert!(c.to.is_none());
        // 沒挑到：名單直接開著；只差這個，選了就能按
        let none = with(&|v| {
            (v["to"], v["to_name"]) = (json!(""), json!(""));
            (v["can_press"], v["why"], v["needs"]) =
                (json!(false), json!("還沒選派給誰"), json!("to"));
        });
        let mut c = Card::default();
        c.take(Some(none.clone()), 0);
        let v = c.view().unwrap();
        assert_eq!((&*v.to.name, v.to.list.len(), v.can), ("還沒選", 2, false));
        c.give("pc/app");
        let v = c.view().unwrap();
        assert!(v.can && v.why.is_none());
        // 還差別的，選了也不能按
        let mut c = Card::default();
        let more = Draft {
            needs: None,
            why: Some("還差標題".into()),
            ..none
        };
        c.take(Some(more), 0);
        c.give("pc/app");
        assert!(!c.view().unwrap().can && press(&mut c, true).is_none());
    }

    /// 他選的那格從名單不見了：不會默默換回她挑的，等他再選；照舊畫面按的那一下也不送
    #[test]
    fn 他選的那格不見了_再選一次才送() {
        let with = |ats: &[&str]| {
            let list: Vec<_> = (ats.iter())
                .map(|at| json!({"at": at, "name": at, "what": "x"}))
                .collect();
            draft(|v| v["choices"] = json!(list))
        };
        let mut c = Card::default();
        c.take(Some(with(&["pc/figures", "pc/app"])), 0);
        let hers = c.view().unwrap().seen;
        c.give("pc/app");
        let old = c.view().unwrap().seen;
        assert_eq!(c.clone().press(true, &hers), None, "畫面還寫著她挑的");
        for _ in 0..2 {
            c.take(Some(with(&["pc/figures"])), 0);
            let v = c.view().unwrap();
            assert_eq!((&*v.to.name, v.can, v.beside), ("還沒選", false, None));
            assert_eq!(v.why.as_deref(), Some(GONE));
            assert_eq!(v.to.list.len(), 1, "她挑的那格也要能選");
            assert_eq!(c.press(true, &old), None);
            assert_eq!(press(&mut c, true), None);
            assert!(c.again().is_some());
        }
        c.give("pc/figures");
        assert_eq!(c.clone().press(true, &old), None, "按的是寫著另一格的畫面");
        assert_eq!(
            press(&mut c, true).unwrap().to.as_deref(),
            Some("pc/figures")
        );
    }

    /// 圖一張一張由他勾：後端說預設要送也不算。勾了才寫會留在任務卡上；拿掉的不送
    #[test]
    fn 圖預設不送_勾了才寫會留著() {
        let mut c = card();
        assert_eq!(c.view().unwrap().kept, None);
        c.flip("s1");
        c.flip("i41");
        c.flip("沒有這樣");
        assert_eq!(c.view().unwrap().kept, Some(KEPT));
        assert_eq!(c.view().unwrap().rows[1].act, "放回");
        assert_eq!(press(&mut c, true).unwrap().keep, ["doc", "s2", "i41"]);
        assert_eq!(press(&mut c, true), None, "還沒回：連按不會送兩次");
        assert_eq!(c.view().unwrap().beside.as_deref(), Some(SENDING));
        c.flip("i40");
        c.pressed(Err("連線失敗".into()));
        let v = c.view().unwrap();
        assert_eq!(
            (v.why.as_deref(), v.beside.as_deref()),
            (Some("連線失敗"), Some("派給 Nook 圖形"))
        );
        assert_eq!(
            press(&mut c, true).unwrap().keep,
            ["doc", "s2", "i41"],
            "勾的都還在"
        );
    }

    /// 收起來的那幾樣只能是不送的
    #[test]
    fn 會送出去的一定列出來() {
        let mut c = card();
        c.show_all();
        c.flip("i41");
        c.all = false;
        let v = c.view().unwrap();
        assert_eq!((v.rows.len(), v.more), (5, None));
        let more = |v: &mut Value| {
            let at = |i: i32| json!({"id": format!("s{i}"), "kind": "wiki", "title": "一頁", "on": i != 9});
            v["attach"] = (3..10).map(at).collect();
        };
        let mut c = Card::default();
        c.take(Some(draft(more)), 0);
        let v = c.view().unwrap();
        assert_eq!((v.rows.len(), v.more.as_deref()), (6, Some("還有 1 樣")));
    }

    /// 送到了、回應掉了：自己去問一次，已經收下的就收成一行，不留著「連線失敗」
    #[test]
    fn 斷線後自己查有沒有收到() {
        let mut c = card();
        press(&mut c, true).unwrap();
        c.pressed(Err("連線失敗".into()));
        assert_eq!(c.again(), Some(Duration::from_secs(4)));
        let mut lost = c.clone();
        c.take(Some(draft(|v| v["state"] = json!("pressed"))), c.turn());
        let v = c.view().unwrap();
        assert!(v.folded.is_some() && v.why.is_none(), "{v:?}");
        // 真的沒送到：原因還在，不一直問
        lost.take(Some(draft(|_| ())), lost.turn());
        assert_eq!(lost.view().unwrap().why.as_deref(), Some("連線失敗"));
        assert_eq!(lost.again(), None);
    }

    /// 她改了草稿：內容沒變的留著他的選擇，同一個編號換成別的內容就回預設；換一張全部重來
    #[test]
    fn 改版後_換了內容的不沿用他的勾() {
        let mut c = card();
        c.flip("s1");
        c.flip("s2");
        c.flip("i40");
        c.take(
            Some(draft(|v| {
                v["rev"] = json!(3);
                v["attach"][1]["title"] = json!("另一本");
                v["attach"][1]["ref"]["id"] = json!(9);
            })),
            0,
        );
        assert_eq!(press(&mut c, true).unwrap().keep, ["doc", "s1", "i40"]);
        let mut c = card();
        c.flip("i40");
        c.read(true);
        c.take(Some(draft(|v| v["id"] = json!("d8"))), 0);
        assert_eq!(press(&mut c, true).unwrap().keep, ["doc", "s1", "s2"]);
        // 正在看的全文換了一版：關掉，不讓他以為看過了
        let mut c = card();
        c.read(true);
        c.take(Some(draft(|v| v["attach"][0]["text"] = json!("新的"))), 0);
        assert_eq!(c.view().unwrap().reading, None);
    }

    /// 按之前就去問的，按了才回來：不把按過的蓋回可以按
    #[test]
    fn 晚到的舊草稿不蓋掉按過的() {
        let mut c = card();
        let before = c.turn();
        press(&mut c, true).unwrap();
        assert!(!c.take(Some(draft(|_| ())), c.turn()));
        c.pressed(Ok(Pressed::Took(draft(|v| v["state"] = json!("pressed")))));
        assert!(!c.take(Some(draft(|_| ())), before));
        let folded = |c: &Card| c.view().unwrap().folded;
        assert_eq!(folded(&c).unwrap(), "交給 Nook 圖形 了，等著開任務");
        assert_eq!(press(&mut c, true), None);
        assert_eq!(c.again(), Some(Duration::from_secs(4)));
        let opened = |v: &mut Value| v["state"] = json!("opened");
        assert!(
            c.take(Some(draft(opened)), c.turn()),
            "開好了：對話裡多一則"
        );
        assert_eq!(c.view(), None, "對話裡有「開好了 #1310」那一行了");
        assert_eq!(c.again(), Some(Duration::from_secs(60)), "等結果");
        assert!(!c.take(Some(draft(opened)), c.turn()));
    }

    #[test]
    fn 派不出去時不能按_但可以說先不要() {
        let no = |v: &mut Value| {
            (v["can_press"], v["why"]) = (json!(false), json!("現在派不出去，等一下再試"))
        };
        let mut c = Card::default();
        c.take(Some(draft(no)), 0);
        let v = c.view().unwrap();
        assert_eq!(
            (v.can, v.why.as_deref()),
            (false, Some("現在派不出去，等一下再試"))
        );
        assert_eq!(press(&mut c, true), None);
        assert_eq!(c.again(), Some(Duration::from_secs(30)));
        assert!(!press(&mut c, false).unwrap().make);
        c.pressed(Ok(Pressed::Took(draft(|v| v["state"] = json!("declined")))));
        assert_eq!((c.view(), c.again()), (None, None));
        // 按的時候名單剛好過期：同一版被退，寫派不出去，不說草稿變了
        let mut c = card();
        press(&mut c, true).unwrap();
        c.pressed(Ok(Pressed::Changed(draft(no))));
        assert_eq!(c.view().unwrap().why, v.why);
    }

    #[test]
    fn 按下去送的是看到的那一版_變了換上新的() {
        let took = json!({"draft": raw()}).to_string();
        let new = json!({"detail": "草稿變了，看一下再按", "draft": draft_json(3)}).to_string();
        let (base, h) = serve_many(vec![
            reply("200 OK", "", took.as_bytes()),
            reply("409 Conflict", "", new.as_bytes()),
            reply(
                "404 Not Found",
                "",
                r#"{"detail":"沒有這張草稿"}"#.as_bytes(),
            ),
        ]);
        let api = client(&base);
        let mut c = card();
        let p = press(&mut c, true).unwrap();
        assert!(matches!(api.press_draft(&p), Ok(Pressed::Took(_))));
        let got = api.press_draft(&p).unwrap();
        c.pressed(Ok(got));
        let v = c.view().unwrap();
        assert_eq!(v.why.as_deref(), Some("草稿變了，看一下再按"));
        assert_eq!(press(&mut c, true).unwrap().rev, 3);
        assert_eq!(api.press_draft(&p).unwrap_err().to_string(), "沒有這張草稿");
        let heads = h.join().unwrap();
        assert!(
            heads[0].starts_with("post /knowledge/agents/chief/draft/d7/press "),
            "{}",
            heads[0]
        );
        // 編號會接進網址：怪的不連線，直接說讀不懂
        for id in [
            "",
            "../say",
            "a/b",
            "d7?x=1",
            "d7#",
            "%2e",
            "d 7",
            "12345678901",
        ] {
            let odd = Press {
                id: id.into(),
                ..p.clone()
            };
            let e = api.press_draft(&odd).unwrap_err().to_string();
            assert!(e.contains("讀不懂"), "{id}: {e}");
        }
    }

    /// 派給誰真的放進送出的內容：少了會送到後端記的那一格
    #[test]
    fn 要做送出去的內容帶著派給誰() {
        let took = json!({"draft": raw()}).to_string();
        let (base, h) = serve_many(vec![
            reply("200 OK", "", took.as_bytes()),
            reply("200 OK", "", took.as_bytes()),
        ]);
        let api = client(&base);
        let mut c = Card::default();
        let list = json!([{"at": "pc/figures", "name": "a"}, {"at": "pc/app", "name": "b"}]);
        c.take(Some(draft(|v| v["choices"] = list)), 0);
        c.give("pc/app");
        api.press_draft(&press(&mut c.clone(), true).unwrap())
            .unwrap();
        api.press_draft(&press(&mut c, false).unwrap()).unwrap();
        let sent: Vec<Value> = (h.join().unwrap().iter())
            .map(|r| serde_json::from_str(&r[r.find('{').unwrap()..]).unwrap())
            .collect();
        assert_eq!(
            (&sent[0]["to"], &sent[0]["do"]),
            (&json!("pc/app"), &json!(true))
        );
        assert!(sent[1].get("to").is_none());
    }

    #[test]
    fn 新的一版剛到_按到舊畫面的那一下不算() {
        let mut c = card();
        let old = c.view().unwrap().seen;
        let t = c.turn();
        c.take(Some(draft(|v| v["rev"] = json!(3))), t);
        assert_eq!(c.press(true, &old), None);
        assert_eq!(c.view().unwrap().why.as_deref(), Some(CHANGED));
        assert_eq!(press(&mut c, true).unwrap().rev, 3);
    }

    fn draft_json(rev: i64) -> Value {
        let mut v = raw();
        v["rev"] = json!(rev);
        v
    }
}
