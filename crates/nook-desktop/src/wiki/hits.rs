//! 搜尋結果和它的返回（家裡、這台電腦共用）：從結果點開一頁，按返回先回到那份結果，不用再搜一次。

use gpui_kit::{ScrollHandle, SharedString};

/// 搜的字、結果
type List<T> = (SharedString, Vec<T>);

pub(crate) struct Hits<T> {
    /// 有就顯示結果，蓋在頁上
    pub(crate) now: Option<List<T>>,
    /// 從結果點開的那頁：開它時返回清單有幾頁、那份結果。跟 `now` 同時有＝已經返回到結果，底下那頁退掉了
    came: Option<(usize, List<T>)>,
    pub(crate) scroll: ScrollHandle,
}

impl<T> Default for Hits<T> {
    fn default() -> Self {
        Self {
            now: None,
            came: None,
            scroll: ScrollHandle::default(),
        }
    }
}

impl<T: Clone> Hits<T> {
    /// 新搜的一份
    pub(crate) fn put(&mut self, q: SharedString, hits: Vec<T>) {
        self.now = Some((q, hits));
        self.came = None;
        self.scroll.set_offset(Default::default());
    }

    /// 底下那頁已經退掉了：再開別頁時它不進返回清單
    pub(crate) fn left(&self) -> bool {
        self.now.is_some() && self.came.is_some()
    }

    /// 要開一頁；`depth` 是這時返回清單有幾頁。結果蓋著就收起來，返回時再拿出來
    pub(crate) fn open(&mut self, push: bool, depth: usize) {
        if let Some(l) = self.now.take() {
            self.came = push.then_some((depth, l));
        }
    }

    /// 從結果點的那頁開不了：結果放回來。`left` 是開之前的 [`Self::left`]
    pub(crate) fn failed(&mut self, left: bool) {
        self.now = self.came.as_ref().map(|(_, l)| l.clone());
        if !left {
            self.came = None;
        }
    }

    pub(crate) fn can_back(&self, depth: usize) -> bool {
        self.now.is_some() || self.came.as_ref().is_some_and(|(d, _)| *d == depth)
    }

    /// 按返回；false 是這裡沒有要退的，照返回清單走
    pub(crate) fn back(&mut self, depth: usize) -> bool {
        if self.now.take().is_some() {
            return self.came.take().is_none() || depth == 0;
        }
        let list = self.came.as_ref().filter(|(d, _)| *d == depth);
        self.now = list.map(|(_, l)| l.clone());
        self.now.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found() -> Hits<u8> {
        let mut h = Hits::default();
        h.put("均線".into(), vec![1, 2]);
        h
    }

    #[test]
    fn 從結果點開_返回先回到結果_再返回才是搜尋前那頁() {
        let mut h = found();
        // 首頁搜的，點開一頁：首頁進返回清單
        assert!(!h.left());
        h.open(true, 1);
        assert!(h.now.is_none() && h.can_back(1));
        // 那頁再點連結進去、返回：結果還不出來
        h.open(true, 2);
        assert!(!h.back(2));
        assert!(h.back(1));
        assert_eq!(h.now.as_ref().map(|(_, v)| v.len()), Some(2));
        // 底下那頁退掉了：點第二筆時不進清單，返回照樣回到結果
        assert!(h.left());
        h.open(true, 1);
        assert!(h.back(1));
        assert!(!h.back(1), "再返回交給返回清單");
        assert!(h.now.is_none() && !h.can_back(1));
    }

    #[test]
    fn 剛搜完按返回_只收起結果() {
        let mut h = found();
        assert!(h.can_back(0) && h.back(3));
        assert!(h.now.is_none() && !h.back(3));
        // 看過結果裡的一頁又搜新的：返回收起新的這份，不跳掉現在這頁
        let mut h = found();
        h.open(true, 1);
        h.put("量價".into(), vec![3]);
        assert!(h.back(1));
        assert!(h.now.is_none());
    }

    #[test]
    fn 點的那頁開不了_結果還在() {
        let mut h = found();
        h.open(true, 1);
        h.failed(false);
        assert!(h.now.is_some() && !h.left());
        h.open(true, 1);
        assert!(h.back(1));
        let left = h.left();
        h.open(true, 1);
        h.failed(left);
        assert!(h.left());
    }
}
