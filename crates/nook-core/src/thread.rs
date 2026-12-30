//! 換頁接著聊（#1196）：對話留在畫面上，換了在看的東西就多一段，寫一行「現在在看：…」。
//! 後端照舊一個東西一串；這裡只管畫面上哪幾則屬於哪一串，不連網、不存檔。

use crate::natasha::keepable;

/// 對話串的一則。後端存好的 `id` 是正的；還沒送到、只在畫面上的用負的
pub trait Row {
    fn id(&self) -> i64;
    /// 這則是不是 `id`：後端把她連著回的幾則接成一則時，其他幾則的 id 也算
    fn has(&self, id: i64) -> bool {
        self.id() == id
    }
}

/// 離上一句超過這麼久再換頁，就換成那頁以前的，不接在同一條上（後端給她看的前文也是這麼久）
pub const TOGETHER_SECS: i64 = 30 * 60;

/// 畫面上的一段：從第 `from` 則起，在聊 `topic` 這一串
#[derive(Debug, Clone, PartialEq)]
pub struct Part<L> {
    pub from: usize,
    /// 後端的哪一串；None 是一般那串
    pub topic: Option<String>,
    pub label: String,
    /// 這一串裡 id 在這之前的是以前聊的，收在 `older`，按了才展開
    since: i64,
    pub older: Vec<L>,
}

/// 某一則在對話的哪裡（[`Thread::spot`]）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    /// 畫在對話裡，第幾則
    Line(usize),
    /// 收在第幾段的「這頁以前聊過」
    Folded(usize),
}

/// 換頁之後要做什麼
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turned {
    /// 還是同一串
    Same,
    /// 接著聊：多一段，去拿這一串以前聊的（[`Thread::older`]）
    Kept,
    /// 換到別頁沒說話又換回來：拿過了
    Back,
    /// 整條換掉：清空了，去拿這一串
    Fresh,
}

#[derive(Debug, Clone)]
pub struct Thread<L> {
    lines: Vec<L>,
    /// 至少一段；第一段從 0 起
    parts: Vec<Part<L>>,
    /// 這次開 App 之後最近說話的時刻（unix 秒）；還沒說過就沒有「剛才」可以接
    spoke: Option<i64>,
    /// 這一條上有這次才說的（不只是載回來以前聊的）
    said: bool,
    /// 這是重開前畫著的那一串（[`Thread::resume`]），還沒接上現在這頁；true 是拿到了（或拿不到）
    resumed: Option<bool>,
}

impl<L: Row> Default for Thread<L> {
    fn default() -> Self {
        Self::new(None, String::new())
    }
}

impl<L: Row> Thread<L> {
    pub fn new(topic: Option<String>, label: String) -> Self {
        Thread {
            lines: Vec::new(),
            parts: vec![Part::at(0, topic, label, 0)],
            spoke: None,
            said: false,
            resumed: None,
        }
    }

    /// 重開 App 後先拿關掉前畫著的那一串，拿到了再 [`Thread::turn`] 接上現在這頁：離多久都接得上
    pub fn resume(topic: Option<String>, label: String) -> Self {
        Thread {
            resumed: Some(false),
            ..Self::new(topic, label)
        }
    }

    /// 正在拿重開前那一串：先不換成現在這頁
    pub fn resuming(&self) -> bool {
        self.resumed == Some(false)
    }

    /// 那一串拿到了，或拿不到
    pub fn arrived(&mut self) {
        self.resumed = self.resumed.map(|_| true);
    }

    /// 最近說過話的是哪一串、叫什麼，重開後接回用；畫面上沒有對話、不能記的（日報、本機檔）就沒有
    pub fn talk(&self) -> Option<(Option<String>, String)> {
        if self.lines.is_empty() {
            return None;
        }
        let p = (self.parts.iter()).rfind(|p| p.from < self.lines.len())?;
        keepable(p.topic.as_deref()).then(|| (p.topic.clone(), p.label.clone()))
    }

    pub fn lines(&self) -> &[L] {
        &self.lines
    }

    pub fn parts(&self) -> &[Part<L>] {
        &self.parts
    }

    pub fn find(&mut self, id: i64) -> Option<&mut L> {
        self.lines.iter_mut().find(|l| l.id() == id)
    }

    fn now(&self) -> &Part<L> {
        self.parts.last().expect("至少一段")
    }

    /// 現在這一段是哪一串
    pub fn topic(&self) -> Option<&str> {
        self.now().topic.as_deref()
    }

    pub fn label(&self) -> &str {
        &self.now().label
    }

    /// 名字比頁晚到（Wiki 標題還在載）：現在這段改寫成對的
    pub fn name(&mut self, label: String) {
        self.parts.last_mut().expect("至少一段").label = label;
    }

    /// 名字跟不跟著頁換：有自己那一串的（頁名晚到）都跟；一般那串這次說過話以後，照說的時候那一頁
    pub fn follows(&self) -> bool {
        self.topic().is_some() || self.quiet() || !self.said
    }

    /// 現在這段還沒有說過話
    pub fn quiet(&self) -> bool {
        self.now().from == self.lines.len()
    }

    /// 他說了一句、她回完了：接著聊的 30 分鐘從這時算起
    pub fn spoke(&mut self, now: i64) {
        self.spoke = Some(now);
    }

    pub fn push(&mut self, line: L) {
        self.said = true;
        self.lines.push(line);
    }

    /// 拿掉一則（再送一次、送不出去）
    pub fn remove(&mut self, id: i64) {
        let Some(i) = self.lines.iter().position(|l| l.id() == id) else {
            return;
        };
        self.lines.remove(i);
        for p in &mut self.parts {
            p.from -= usize::from(p.from > i);
        }
    }

    /// 在看的東西換成 `topic`
    pub fn turn(&mut self, topic: Option<String>, label: String, now: i64) -> Turned {
        if self.topic() == topic.as_deref() {
            return Turned::Same;
        }
        let near = self.resumed.take().is_some()
            || (self.spoke).is_some_and(|at| (0..=TOGETHER_SECS).contains(&(now - at)));
        if !near || self.lines.is_empty() {
            let spoke = self.spoke;
            *self = Self::new(topic, label);
            self.spoke = spoke;
            return Turned::Fresh;
        }
        // 路過的頁沒說話：不留一行
        if self.quiet() && self.parts.len() > 1 {
            self.parts.pop();
            if self.topic() == topic.as_deref() {
                return Turned::Back;
            }
        }
        let since = self.lines.iter().map(L::id).max().unwrap_or(0).max(0);
        self.parts
            .push(Part::at(self.lines.len(), topic, label, since));
        Turned::Kept
    }

    /// 後端給的 `topic` 那一串 `rows`（舊的在前）：以前聊的收進最後那一段的 `older`，畫面上的不動
    pub fn older(&mut self, topic: Option<&str>, rows: Vec<L>) {
        if let Some(i) = self.part(topic) {
            let (_, older) = self.split(i, rows);
            self.parts[i].older = older;
        }
    }

    /// 後端給的 `topic` 那一串 `rows`（舊的在前）：換掉最後那一段。
    /// `sending`：還在路上的那幾則，後端還沒有，留著。畫面上已經沒有這一串就不管，回 false
    pub fn merge(
        &mut self,
        topic: Option<&str>,
        rows: Vec<L>,
        sending: impl Fn(i64) -> bool,
    ) -> bool {
        let Some(i) = self.part(topic) else {
            return false;
        };
        let newest = rows.iter().map(L::id).max().unwrap_or(0);
        let (mut new, older) = self.split(i, rows);
        self.parts[i].older = older;
        let (from, to) = self.range(i);
        // 去拿的時候才送到的那幾則也留著
        let was = self.lines.splice(from..to, std::iter::empty());
        new.extend(was.filter(|l| l.id() > newest || sending(l.id())));
        let n = new.len();
        self.lines.splice(from..from, new);
        for p in &mut self.parts[i + 1..] {
            p.from = p.from + n - (to - from);
        }
        true
    }

    /// 後端給的 `topic` 那一串某一則前後那段 `rows`（字幕框要找的不在畫面上，#1211）：哪裡都還沒有的照 id 排進去。
    /// 比那一段畫著的還早的收進那一段的「以前聊過」；落在畫著的中間（先跳過更早的、留下缺口）的直接插進對話。
    /// 回插進對話的那幾則現在在第幾則（由小到大）；畫面上已經沒有這一串回 None
    pub fn around(&mut self, topic: Option<&str>, mut rows: Vec<L>) -> Option<Vec<usize>> {
        let i = self.part(topic)?;
        let has = |ls: &[L], id: i64| ls.iter().any(|l| l.id() == id);
        rows.retain(|l| {
            l.id() > 0
                && !has(&self.lines, l.id())
                && !self.parts.iter().any(|p| has(&p.older, l.id()))
        });
        rows.sort_by_key(L::id);
        rows.dedup_by_key(|l| l.id());
        let mut put = Vec::new();
        for l in rows {
            let (from, to) = self.range(i);
            let shown = &self.lines[from..to];
            // 後端存好的才有順序；還在送的（負的）不算
            let Some(last) = shown.iter().rposition(|x| x.id() > 0) else {
                self.parts[i].older.push(l);
                continue;
            };
            let first = shown.iter().position(|x| x.id() > 0).unwrap_or(last);
            if l.id() < shown[first].id() {
                self.parts[i].older.push(l);
                continue;
            }
            let at = from
                + (shown.iter().position(|x| x.id() > l.id()))
                    .filter(|&k| k <= last)
                    .unwrap_or(last + 1);
            self.lines.insert(at, l);
            for p in &mut self.parts[i + 1..] {
                p.from += 1;
            }
            for k in put.iter_mut().filter(|k| **k >= at) {
                *k += 1;
            }
            put.push(at);
        }
        self.parts[i].older.sort_by_key(L::id);
        put.sort_unstable();
        Some(put)
    }

    /// 展開第 `i` 段以前聊的
    pub fn unfold(&mut self, i: usize) {
        let Some(p) = self.parts.get_mut(i) else {
            return;
        };
        let older = std::mem::take(&mut p.older);
        p.since = 0;
        let (from, n) = (p.from, older.len());
        self.lines.splice(from..from, older);
        for p in &mut self.parts[i + 1..] {
            p.from += n;
        }
    }

    /// 某一則在哪（字幕框「到對話裡看前後」，#1211）：已經畫在對話裡的第幾則，
    /// 或收在第幾段的「這頁以前聊過」裡（先 [`Thread::unfold`] 再找一次）
    pub fn spot(&self, id: i64) -> Option<Spot> {
        if let Some(i) = self.lines.iter().position(|l| l.has(id)) {
            return Some(Spot::Line(i));
        }
        (self.parts.iter())
            .position(|p| p.older.iter().any(|l| l.has(id)))
            .map(Spot::Folded)
    }

    /// 這一串最後的那一段
    fn part(&self, topic: Option<&str>) -> Option<usize> {
        (self.parts.iter()).rposition(|p| p.topic.as_deref() == topic)
    }

    fn range(&self, i: usize) -> (usize, usize) {
        let to = self.parts.get(i + 1).map_or(self.lines.len(), |p| p.from);
        (self.parts[i].from, to)
    }

    /// 第 `i` 段的、以前聊的；別段已經畫著的、別段收著的「以前聊過」不再放一次
    /// （同一頁來回兩次，兩段都展開也不會同樣的句子出現兩遍）
    fn split(&self, i: usize, rows: Vec<L>) -> (Vec<L>, Vec<L>) {
        let (from, to) = self.range(i);
        let has = |ls: &[L], id: i64| ls.iter().any(|l| l.id() == id);
        let shown = |id: i64| {
            has(&self.lines[..from], id)
                || has(&self.lines[to..], id)
                || (self.parts.iter().enumerate()).any(|(j, p)| j != i && has(&p.older, id))
        };
        let since = self.parts[i].since;
        rows.into_iter()
            .filter(|l| !shown(l.id()))
            .partition(|l| l.id() > since)
    }
}

impl<L> Part<L> {
    fn at(from: usize, topic: Option<String>, label: String, since: i64) -> Self {
        Part {
            from,
            topic,
            label,
            since,
            older: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Row for i64 {
        fn id(&self) -> i64 {
            *self
        }
    }

    fn some(s: &str) -> Option<String> {
        Some(s.into())
    }

    /// 在書 a 聊過兩則（1、2），10 秒前剛說話
    fn book() -> Thread<i64> {
        let mut t = Thread::new(some("book:a"), "書".into());
        assert!(t.merge(Some("book:a"), vec![1, 2], |_| false));
        t.spoke(100);
        t
    }

    fn froms(t: &Thread<i64>) -> Vec<usize> {
        t.parts().iter().map(|p| p.from).collect()
    }

    #[test]
    fn 重開後接回畫著的那串_再接上現在這頁() {
        let mut t = book();
        assert_eq!(t.turn(some("wiki:x"), "頁".into(), 110), Turned::Kept);
        // 在新的頁還沒說話：要接回的是書那串
        let (topic, label) = t.talk().unwrap();
        assert_eq!((topic.as_deref(), label.as_str()), (Some("book:a"), "書"));

        let mut t = Thread::resume(topic, label);
        assert!(t.resuming());
        assert!(t.merge(Some("book:a"), vec![1, 2], |_| false));
        t.arrived();
        assert!(!t.resuming());
        // 隔天才開也接得上
        assert_eq!(t.turn(some("wiki:x"), "頁".into(), 99_999), Turned::Kept);
        assert_eq!((t.lines(), froms(&t)), (&[1, 2][..], vec![0, 2]));
        // 只有這一次：之後照平常 30 分鐘
        assert_eq!(t.turn(some("wiki:y"), "頁二".into(), 99_999), Turned::Fresh);

        // 日報、自己電腦上的檔：重開不接回，電腦和手機都是
        for own in ["daily:2026-12-28", "chip:本機檔/a.v"] {
            let mut t = Thread::new(some(own), "不記".into());
            assert!(t.merge(Some(own), vec![1, 2], |_| false));
            assert_eq!(t.talk(), None, "{own}");
        }
        // 那串拿不到：照平常拿現在這頁的
        let mut t = Thread::<i64>::resume(some("book:a"), "書".into());
        assert_eq!(t.turn(some("wiki:x"), "頁".into(), 110), Turned::Fresh);
        assert_eq!(t.talk(), None);
    }

    #[test]
    fn 找某一則_畫著的_收著的_沒有的() {
        let mut t = book();
        t.turn(some("wiki:x"), "頁".into(), 110);
        t.older(Some("wiki:x"), vec![-7, 0]);
        assert_eq!(t.spot(2), Some(Spot::Line(1)));
        assert_eq!(t.spot(-7), Some(Spot::Folded(1)));
        assert_eq!(t.spot(99), None);
        t.unfold(1);
        assert_eq!(t.spot(-7), Some(Spot::Line(2)));
    }

    /// 書 a 最近拿回來 20–22；要找的 5 比這還早：拿 5 前後那段（3–6、20、21），比畫著的還早的收進「以前聊過」
    #[test]
    fn 比拿回來的還早_拿前後那段收進以前聊過() {
        let mut t = Thread::new(some("book:a"), "書".into());
        assert!(t.merge(Some("book:a"), vec![20, 21, 22], |_| false));
        assert_eq!(t.spot(5), None);
        assert_eq!(
            t.around(Some("book:a"), vec![6, 5, 4, 3, 20, 21]),
            Some(vec![])
        );
        assert_eq!(t.lines(), &[20, 21, 22][..]);
        assert_eq!(t.parts()[0].older, vec![3, 4, 5, 6]);
        assert_eq!(t.spot(5), Some(Spot::Folded(0)));
        // 再拿一次同一段不會多出兩份；已經收著的照 id 排
        t.around(Some("book:a"), vec![1, 2, 3, 4]);
        assert_eq!(t.parts()[0].older, vec![1, 2, 3, 4, 5, 6]);
        t.unfold(0);
        assert_eq!(t.spot(5), Some(Spot::Line(4)));
        // 換到別串了：不收
        t.spoke(100);
        t.turn(some("wiki:x"), "頁".into(), 110);
        assert_eq!(t.around(Some("media:9"), vec![1]), None);
    }

    /// 先跳過很早的（1–6 展開了），再找中間缺口裡的 12：插進 6 和 20 中間，照 id 排、不重複；
    /// 後面那段跟著移，還在送的（負的）留在最後
    #[test]
    fn 先跳很早的再找中間的_插進缺口() {
        let mut t = Thread::new(some("book:a"), "書".into());
        t.merge(Some("book:a"), vec![20, 21], |_| false);
        t.around(Some("book:a"), vec![1, 2, 5, 6]);
        t.unfold(0);
        t.push(-3);
        assert_eq!(t.lines(), &[1, 2, 5, 6, 20, 21, -3][..]);
        assert_eq!(
            t.around(Some("book:a"), vec![4, 11, 12, 6, 13, 20]),
            Some(vec![2, 5, 6, 7])
        );
        assert_eq!(t.lines(), &[1, 2, 4, 5, 6, 11, 12, 13, 20, 21, -3][..]);
        assert_eq!(t.spot(12), Some(Spot::Line(6)));
        // 比最後那則還新、後端先回的：接在存好的後面、還在送的前面
        assert_eq!(t.around(Some("book:a"), vec![30]), Some(vec![10]));
        assert_eq!(t.lines()[10..], [30, -3]);
    }

    /// 換頁之後找前一段的：插在那一段裡，後面那段的起點跟著移
    #[test]
    fn 插進前一段_後面那段跟著移() {
        let mut t = book();
        t.turn(some("wiki:x"), "頁".into(), 110);
        t.push(30);
        assert_eq!(froms(&t), [0, 2]);
        // 2 已經畫著不再放；3 插在第一段的 2 後面，第二段從 3 起
        assert_eq!(t.around(Some("book:a"), vec![2, 3]), Some(vec![2]));
        assert_eq!(t.lines(), &[1, 2, 3, 30][..]);
        assert_eq!(froms(&t), [0, 3]);
    }

    #[test]
    fn 換頁不清空_多一段_以前聊的收著() {
        let mut t = book();
        assert_eq!(t.turn(some("wiki:x"), "頁".into(), 110), Turned::Kept);
        assert_eq!((t.lines(), t.label()), (&[1, 2][..], "頁"));
        assert!(t.quiet());
        assert_eq!(t.turn(some("wiki:x"), "頁".into(), 111), Turned::Same);
        // id 不超過換頁那時最新的，是以前在這頁聊的
        t.older(Some("wiki:x"), vec![-7, 0, 1]);
        assert_eq!(t.parts()[1].older, [-7, 0]);
        t.push(3);
        assert!(t.merge(Some("wiki:x"), vec![-7, 0, 3, 4], |_| false));
        assert_eq!(t.lines(), [1, 2, 3, 4]);
        t.unfold(1);
        assert_eq!(t.lines(), [1, 2, -7, 0, 3, 4]);
        // 展開之後再收尾，以前的還在
        assert!(t.merge(Some("wiki:x"), vec![5, 6], |_| false));
        assert_eq!(t.lines(), [1, 2, 5, 6]);
        assert!(t.parts()[1].older.is_empty());
    }

    #[test]
    fn 路過的頁沒說話不留一行() {
        let mut t = book();
        t.turn(some("wiki:x"), "頁".into(), 110);
        assert_eq!(t.turn(None, "一般".into(), 111), Turned::Kept);
        assert_eq!(t.parts().len(), 2);
        assert_eq!(t.turn(some("book:a"), "書".into(), 112), Turned::Back);
        assert_eq!(t.parts().len(), 1);
        assert_eq!(t.lines(), [1, 2]);
    }

    #[test]
    fn 太久沒說話_或還沒說過_整條換掉() {
        let mut t = book();
        assert_eq!(t.turn(None, "一般".into(), 100 + 1801), Turned::Fresh);
        assert!(t.lines().is_empty() && t.parts().len() == 1 && t.topic().is_none());
        let mut t = Thread::<i64>::new(None, "一般".into());
        t.merge(None, vec![1], |_| false);
        assert_eq!(t.turn(some("book:a"), "書".into(), 5), Turned::Fresh);
        // 時鐘被往回調：當成很久以前
        let mut t = book();
        assert_eq!(t.turn(None, "一般".into(), 50), Turned::Fresh);
    }

    #[test]
    fn 收尾只換那一段_後面幾段跟著移() {
        let mut t = book();
        t.push(3);
        t.push(-9);
        t.turn(some("wiki:x"), "頁".into(), 110);
        t.push(i64::MIN + 5);
        // 上一頁那句現在才收尾：她的回答接在那句後面，打斷的那則換成後端存的
        assert!(t.merge(Some("book:a"), vec![1, 2, 3, 4], |_| false));
        assert_eq!(t.lines(), [1, 2, 3, 4, i64::MIN + 5]);
        assert_eq!(froms(&t), [0, 4]);
        assert!(!t.merge(Some("chip:y"), vec![9], |_| false));
        assert_eq!(t.lines().len(), 5);
    }

    #[test]
    fn 還在送的_剛送到的不會被收尾蓋掉() {
        let mut t = book();
        t.extend([3, 5, i64::MIN + 6, i64::MIN + 7]);
        // 5 是去拿的時候才送到的；7 沒送成
        assert!(t.merge(Some("book:a"), vec![1, 2, 3, 4], |id| id == i64::MIN + 6));
        assert_eq!(t.lines(), [1, 2, 3, 4, 5, i64::MIN + 6]);
    }

    #[test]
    fn 同一頁回來兩次_前一段畫過的不重複() {
        let mut t = book();
        t.turn(None, "一般".into(), 110);
        t.push(3);
        t.turn(some("book:a"), "書".into(), 120);
        t.push(4);
        assert!(t.merge(Some("book:a"), vec![-1, 1, 2, 4, 5], |_| false));
        assert_eq!(t.lines(), [1, 2, 3, 4, 5]);
        assert_eq!(t.parts()[2].older, [-1]);
        // 拿掉中間一則，後面的段跟著往前
        t.remove(3);
        assert_eq!((t.lines(), froms(&t)), (&[1, 2, 4, 5][..], vec![0, 2, 2]));
    }

    #[test]
    fn 同一頁來回兩次_以前聊過只收在一段() {
        let mut t = Thread::new(None, "一般".into());
        assert!(t.merge(None, vec![5], |_| false));
        t.spoke(100);
        t.turn(some("book:a"), "書".into(), 110);
        t.older(Some("book:a"), vec![1, 2]);
        t.extend([6, 7]);
        t.turn(None, "一般".into(), 120);
        t.push(8);
        t.turn(some("book:a"), "書".into(), 130);
        t.older(Some("book:a"), vec![1, 2, 6, 7]);
        assert_eq!(t.parts()[1].older, [1, 2]);
        assert!(t.parts()[3].older.is_empty());
        // 收尾那次也一樣
        t.push(9);
        assert!(t.merge(Some("book:a"), vec![1, 2, 6, 7, 9], |_| false));
        assert!(t.parts()[3].older.is_empty());
        t.unfold(1);
        t.unfold(3);
        assert_eq!(t.lines(), [5, 1, 2, 6, 7, 8, 9]);
    }

    #[test]
    fn 展開之後再收尾_展開的不會又收回去() {
        let mut t = Thread::new(some("book:a"), "書".into());
        assert!(t.merge(Some("book:a"), vec![10, 11], |_| false));
        t.spoke(100);
        t.turn(some("wiki:x"), "頁".into(), 110);
        t.older(Some("wiki:x"), vec![3, 4]);
        t.push(12);
        assert!(t.merge(Some("wiki:x"), vec![3, 4, 12, 13], |_| false));
        t.unfold(1);
        assert_eq!(t.lines(), [10, 11, 3, 4, 12, 13]);
        assert!(t.merge(Some("wiki:x"), vec![3, 4, 12, 13, 14], |_| false));
        assert_eq!(t.lines(), [10, 11, 3, 4, 12, 13, 14]);
        assert!(t.parts()[1].older.is_empty());
    }

    impl Thread<i64> {
        fn extend(&mut self, ids: impl IntoIterator<Item = i64>) {
            ids.into_iter().for_each(|i| self.push(i));
        }
    }

    #[test]
    fn 一般那串只載回以前聊的_名字跟著頁換_說過話才停住() {
        let mut t = Thread::new(None, "館藏".into());
        t.merge(None, vec![1, 2], |_| false);
        assert!(!t.quiet() && t.follows());
        t.name("影音".into());
        t.push(3);
        assert!(!t.follows());
        // 隔很久換了串，又只有以前聊的
        assert_eq!(
            t.turn(Some("wiki:a".into()), "a".into(), 9999),
            Turned::Fresh
        );
        t.turn(None, "館藏".into(), 9999);
        t.merge(None, vec![1, 2, 3], |_| false);
        assert!(t.follows());
    }

    #[test]
    fn 有主題的那串說過話_頁名晚到也跟著改() {
        let mut t = Thread::new(Some("wiki:a".into()), "Wiki".into());
        t.push(1);
        assert!(!t.quiet() && t.follows());
    }
}
