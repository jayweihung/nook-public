//! 一次只留一個的東西（景深、立體模型）。畫面那邊先領號碼再去拿，只有最後領的那號放得進來：
//! 前一張拿得慢、後到，不會把現在這張換掉；下課、登出之後才到的也不留。

use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Mutex;

use crate::lock;

pub(crate) struct Hold<T> {
    no: AtomicI32,
    live: Mutex<Option<(i32, T)>>,
}

impl<T> Hold<T> {
    pub(crate) const fn new() -> Self {
        Self {
            no: AtomicI32::new(0),
            live: Mutex::new(None),
        }
    }

    /// 領下一號（從 1 開始）；不等鎖，UI 執行緒可以叫
    pub(crate) fn next(&self) -> i32 {
        self.no.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// no 還是最後領的：放掉現在留著的（換大的之前先放，不同時佔兩份），回 true
    pub(crate) fn clear(&self, no: i32) -> bool {
        self.set(no, None)
    }

    /// no 還是最後領的才放進來
    pub(crate) fn put(&self, no: i32, it: T) -> bool {
        self.set(no, Some((no, it)))
    }

    fn set(&self, no: i32, it: Option<(i32, T)>) -> bool {
        let mut live = lock(&self.live);
        let on = self.no.load(Ordering::SeqCst) == no;
        if on {
            *live = it;
        }
        on
    }

    /// 留著的是第 no 個才做
    pub(crate) fn with<R>(&self, no: i32, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        let mut live = lock(&self.live);
        live.as_mut().filter(|l| l.0 == no).map(|l| f(&mut l.1))
    }

    /// 下課、登出：放掉，還在路上的也不收
    pub(crate) fn close(&self) {
        let mut live = lock(&self.live);
        self.no.fetch_add(1, Ordering::SeqCst);
        *live = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 舊的後到不換掉現在這個_關掉後才到的不留() {
        let h = Hold::new();
        let (a, b) = (h.next(), h.next());
        assert!(h.put(b, "b"));
        assert!(!h.clear(a) && !h.put(a, "a"));
        assert_eq!(h.with(b, |t| *t), Some("b"));
        assert_eq!(h.with(a, |t| *t), None);
        let c = h.next();
        h.close();
        assert!(!h.put(c, "c") && h.with(c, |_| ()).is_none() && h.with(b, |_| ()).is_none());
    }
}
