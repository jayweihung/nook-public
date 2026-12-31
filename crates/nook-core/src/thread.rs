//! Natasha 那欄畫著的對話（#870、#1473）：每個在看的東西（Wiki 頁、書、影片、範例、課）自己一串，
//! 換頁就整條換成那頁的，不留上一頁的。這裡只管畫面上有哪幾則，不連網、不存檔。

/// 對話串的一則。後端存好的 `id` 是正的；還沒送到、只在畫面上的用負的
pub trait Row {
    fn id(&self) -> i64;
    /// 這則是不是 `id`：後端把她連著回的幾則接成一則時，其他幾則的 id 也算
    fn has(&self, id: i64) -> bool {
        self.id() == id
    }
}

/// 某一則在對話的哪裡（[`Thread::spot`]）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    /// 畫在對話裡，第幾則
    Line(usize),
    /// 收在「更早聊過」
    Folded,
}

#[derive(Debug, Clone)]
pub struct Thread<L> {
    /// 後端的哪一串；None 是一般那串
    topic: Option<String>,
    label: String,
    lines: Vec<L>,
    /// 比 `lines` 早、按了才展開的（[`Thread::around`] 拿回來的）
    older: Vec<L>,
    /// 這一條上有這次才說的（不只是載回來以前聊的）
    said: bool,
}

impl<L: Row> Default for Thread<L> {
    fn default() -> Self {
        Self::new(None, String::new())
    }
}

impl<L: Row> Thread<L> {
    pub fn new(topic: Option<String>, label: String) -> Self {
        Thread {
            topic,
            label,
            lines: Vec::new(),
            older: Vec::new(),
            said: false,
        }
    }

    pub fn lines(&self) -> &[L] {
        &self.lines
    }

    pub fn older(&self) -> &[L] {
        &self.older
    }

    pub fn find(&mut self, id: i64) -> Option<&mut L> {
        self.lines.iter_mut().find(|l| l.id() == id)
    }

    pub fn topic(&self) -> Option<&str> {
        self.topic.as_deref()
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    /// 名字比頁晚到（Wiki 標題還在載）：改寫成對的
    pub fn name(&mut self, label: String) {
        self.label = label;
    }

    /// 名字跟不跟著頁換：有自己那一串的（頁名晚到）都跟；一般那串這次說過話以後，照說的時候那一頁
    pub fn follows(&self) -> bool {
        self.topic.is_some() || !self.said
    }

    pub fn push(&mut self, line: L) {
        self.said = true;
        self.lines.push(line);
    }

    /// 拿掉一則（再送一次、送不出去）
    pub fn remove(&mut self, id: i64) {
        if let Some(i) = self.lines.iter().position(|l| l.id() == id) {
            self.lines.remove(i);
        }
    }

    /// 在看的東西換成 `topic`：換了就清空、回 true，去拿那一串（[`Thread::merge`]）
    pub fn turn(&mut self, topic: Option<String>, label: String) -> bool {
        let turned = self.topic != topic;
        if turned {
            *self = Self::new(topic, label);
        }
        turned
    }

    /// 後端給的 `topic` 那一串 `rows`（舊的在前）：整條換上。
    /// `sending`：還在路上的那幾則，後端還沒有，留著。畫面上已經不是這一串就不管，回 false
    pub fn merge(
        &mut self,
        topic: Option<&str>,
        rows: Vec<L>,
        sending: impl Fn(i64) -> bool,
    ) -> bool {
        if self.topic() != topic {
            return false;
        }
        let newest = rows.iter().map(L::id).max().unwrap_or(0);
        // 去拿的時候才送到的那幾則也留著
        let was = std::mem::replace(&mut self.lines, rows).into_iter();
        (self.lines).extend(was.filter(|l| l.id() > newest || sending(l.id())));
        self.older.clear();
        true
    }

    /// 後端給的 `topic` 那一串某一則前後那段 `rows`（字幕框要找的不在畫面上，#1211）：還沒有的照 id 排進去。
    /// 比畫著的還早的收進 `older`；落在畫著的中間（先跳過更早的、留下缺口）的直接插進對話。
    /// 回插進對話的那幾則現在在第幾則（由小到大）；畫面上已經不是這一串回 None
    pub fn around(&mut self, topic: Option<&str>, mut rows: Vec<L>) -> Option<Vec<usize>> {
        if self.topic() != topic {
            return None;
        }
        let has = |ls: &[L], id: i64| ls.iter().any(|l| l.id() == id);
        rows.retain(|l| l.id() > 0 && !has(&self.lines, l.id()) && !has(&self.older, l.id()));
        rows.sort_by_key(L::id);
        rows.dedup_by_key(|l| l.id());
        let mut put = Vec::new();
        for l in rows {
            // 後端存好的才有順序；還在送的（負的）不算
            let Some(last) = self.lines.iter().rposition(|x| x.id() > 0) else {
                self.older.push(l);
                continue;
            };
            let first = self.lines.iter().position(|x| x.id() > 0).unwrap_or(last);
            if l.id() < self.lines[first].id() {
                self.older.push(l);
                continue;
            }
            let at = (self.lines.iter().position(|x| x.id() > l.id()))
                .filter(|&k| k <= last)
                .unwrap_or(last + 1);
            self.lines.insert(at, l);
            for k in put.iter_mut().filter(|k| **k >= at) {
                *k += 1;
            }
            put.push(at);
        }
        self.older.sort_by_key(L::id);
        put.sort_unstable();
        Some(put)
    }

    /// 展開更早聊過的，回多了幾則（都接在最前面）
    pub fn unfold(&mut self) -> usize {
        let older = std::mem::take(&mut self.older);
        let n = older.len();
        self.lines.splice(0..0, older);
        n
    }

    /// 某一則在哪（字幕框「到對話裡看前後」，#1211）：已經畫在對話裡的第幾則，
    /// 或收在 `older` 裡（先 [`Thread::unfold`] 再找一次）
    pub fn spot(&self, id: i64) -> Option<Spot> {
        let folded = || self.older.iter().any(|l| l.has(id)).then_some(Spot::Folded);
        (self.lines.iter().position(|l| l.has(id)))
            .map(Spot::Line)
            .or_else(folded)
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

    /// 在影片 a 聊過兩則（1、2）
    fn film() -> Thread<i64> {
        let mut t = Thread::new(some("media:a"), "影片".into());
        assert!(t.merge(Some("media:a"), vec![1, 2], |_| false));
        t
    }

    /// 站長 12/31：在 Wiki 看得到剛才影音的討論（#1473）。剛說完話就換頁也一樣
    #[test]
    fn 換頁就換成那頁自己的_上一頁的一句都不留() {
        let mut t = film();
        t.push(3);
        assert!(t.turn(some("wiki:x"), "頁".into()));
        assert!(t.lines().is_empty() && t.older().is_empty());
        assert_eq!((t.topic(), t.label()), (Some("wiki:x"), "頁"));
        assert!(!t.turn(some("wiki:x"), "頁".into()));
        // 影片那一輪現在才收尾、晚到：不畫到這頁
        assert!(!t.merge(Some("media:a"), vec![1, 2, 3, 4], |_| false));
        assert_eq!(t.around(Some("media:a"), vec![1]), None);
        assert!(t.lines().is_empty());
        // 回到影片，那一串還在（後端給的）
        assert!(t.turn(some("media:a"), "影片".into()));
        assert!(t.merge(Some("media:a"), vec![1, 2, 3, 4], |_| false));
        assert_eq!(t.lines(), [1, 2, 3, 4]);
    }

    #[test]
    fn 找某一則_畫著的_收著的_沒有的() {
        let mut t = Thread::new(some("book:a"), "書".into());
        assert!(t.merge(Some("book:a"), vec![20, 21, 22], |_| false));
        assert_eq!(t.spot(5), None);
        // 比拿回來的還早：拿 5 前後那段，收進更早聊過
        assert_eq!(
            t.around(Some("book:a"), vec![6, 5, 4, 3, 20, 21]),
            Some(vec![])
        );
        assert_eq!(t.lines(), [20, 21, 22]);
        assert_eq!(t.spot(5), Some(Spot::Folded));
        // 再拿一次同一段不會多出兩份；已經收著的照 id 排
        t.around(Some("book:a"), vec![1, 2, 3, 4]);
        assert_eq!(t.older(), [1, 2, 3, 4, 5, 6]);
        assert_eq!(t.unfold(), 6);
        assert_eq!(t.spot(5), Some(Spot::Line(4)));
        assert_eq!(t.unfold(), 0);
    }

    /// 先跳過很早的（1–6 展開了），再找中間缺口裡的 12：插進 6 和 20 中間，照 id 排、不重複；
    /// 還在送的（負的）留在最後
    #[test]
    fn 先跳很早的再找中間的_插進缺口() {
        let mut t = Thread::new(some("book:a"), "書".into());
        t.merge(Some("book:a"), vec![20, 21], |_| false);
        t.around(Some("book:a"), vec![1, 2, 5, 6]);
        t.unfold();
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

    #[test]
    fn 還在送的_剛送到的不會被收尾蓋掉() {
        let mut t = film();
        for i in [3, 5, i64::MIN + 6, i64::MIN + 7] {
            t.push(i);
        }
        // 5 是去拿的時候才送到的；7 沒送成
        assert!(t.merge(Some("media:a"), vec![1, 2, 3, 4], |id| id == i64::MIN + 6));
        assert_eq!(t.lines(), [1, 2, 3, 4, 5, i64::MIN + 6]);
        t.remove(5);
        assert_eq!(t.lines(), [1, 2, 3, 4, i64::MIN + 6]);
    }

    #[test]
    fn 名字跟著頁換_一般那串說過話才停住() {
        let mut t = Thread::new(None, "館藏".into());
        t.merge(None, vec![1, 2], |_| false);
        assert!(t.follows());
        t.name("影音".into());
        t.push(3);
        assert!(!t.follows());
        // 有自己那一串的：頁名晚到，說過話也跟著改
        t.turn(some("wiki:a"), "Wiki".into());
        t.push(4);
        assert!(t.follows());
    }
}
