//! 手機的念稿串流：Rust 拿到的聲音放這裡，Android 的喇叭一段一段來讀（`android/voice` 的 Speaker）。一次只有一句。

use std::io::Read;
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

/// 一句的聲音：s16le 單聲道
pub type Sound = Box<dyn Read + Send>;

/// 等後端時多久看一次「停了沒」
const LOOK: Duration = Duration::from_millis(20);
/// 後端回了之後這麼久沒有下一塊（第一塊也算），這句就算完了（跟電腦版 voice-cpal 一樣）；測試裡短一點
const STALL: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 15 });
/// 一句最多收這麼多（24kHz 約三分鐘）：後端出錯一直送也不會把記憶體吃光
const MOST: usize = 8 << 20;

/// 正在念的這句：後端給的在別條執行緒收，這裡只拿收到的
struct Coming {
    more: mpsc::Receiver<Vec<u8>>,
    left: Vec<u8>,
}

#[derive(Default)]
struct Held {
    /// 每停一次加一：停掉之前去拿的那句，回來就丟
    round: u64,
    sound: Option<Coming>,
}

/// 見模組說明；放在 App 的 static
#[derive(Default)]
pub struct Slot(Mutex<Held>);

impl Slot {
    pub const fn new() -> Slot {
        Slot(Mutex::new(Held {
            round: 0,
            sound: None,
        }))
    }

    fn with<T>(&self, f: impl FnOnce(&mut Held) -> T) -> T {
        f(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// 去拿一句，回取樣率；拿的時候被停掉是 `Ok(None)`。
    /// `get` 在自己的執行緒連後端：停了這裡馬上放開，後端卡住也不擋下一句
    pub fn open<E: Send + 'static>(
        &self,
        get: impl FnOnce() -> Result<(u32, Sound), E> + Send + 'static,
    ) -> Result<Option<u32>, E> {
        let round = self.with(|h| {
            h.sound = None;
            h.round
        });
        let (head, opened) = mpsc::channel();
        let (tx, more) = mpsc::channel();
        std::thread::spawn(move || {
            let mut sound = match get() {
                Ok((rate, sound)) => {
                    let _ = head.send(Ok(rate));
                    sound
                }
                Err(e) => {
                    let _ = head.send(Err(e));
                    return;
                }
            };
            // 停掉的那句沒人收了，這條也就結束
            let (mut b, mut got) = (vec![0; 8192], 0);
            while let Ok(n @ 1..) = sound.read(&mut b) {
                got += n;
                if got > MOST || tx.send(b[..n].to_vec()).is_err() {
                    return;
                }
            }
        });
        let got = loop {
            match opened.recv_timeout(LOOK) {
                Ok(got) => break got,
                Err(mpsc::RecvTimeoutError::Timeout) if self.with(|h| h.round == round) => {}
                Err(_) => return Ok(None),
            }
        };
        self.with(|h| {
            if h.round != round {
                return Ok(None);
            }
            let rate = got?;
            h.sound = Some(Coming {
                more,
                left: Vec::new(),
            });
            Ok(Some(rate))
        })
    }

    /// 接著讀；0 是這句完了、被停掉了、斷了
    pub fn read(&self, buf: &mut [u8]) -> usize {
        let Some((round, mut s)) = self.with(|h| Some((h.round, h.sound.take()?))) else {
            return 0;
        };
        let asked = Instant::now();
        while s.left.is_empty() {
            match s.more.recv_timeout(LOOK) {
                Ok(b) => s.left = b,
                Err(mpsc::RecvTimeoutError::Timeout)
                    if asked.elapsed() < STALL && self.with(|h| h.round == round) => {}
                Err(_) => return 0,
            }
        }
        let n = s.left.len().min(buf.len());
        buf[..n].copy_from_slice(&s.left[..n]);
        s.left.drain(..n);
        self.with(|h| {
            if h.round != round {
                return 0;
            }
            h.sound = Some(s);
            n
        })
    }

    /// 停：手上的丟掉，還在路上的回來也不要
    pub fn stop(&self) {
        self.with(|h| {
            h.round += 1;
            h.sound = None;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sound(n: usize) -> Result<(u32, Sound), ()> {
        Ok((24_000, Box::new(std::io::Cursor::new(vec![1u8; n]))))
    }

    #[test]
    fn 停掉之後才回來的那句不念() {
        static S: Slot = Slot::new();
        let mut b = [0u8; 4];
        assert_eq!(S.open(|| sound(6)), Ok(Some(24_000)));
        assert_eq!([S.read(&mut b), S.read(&mut b), S.read(&mut b)], [4, 2, 0]);
        // 還在跟後端拿的時候停掉
        let late = S.open(|| {
            S.stop();
            sound(6)
        });
        assert_eq!((late, S.read(&mut b)), (Ok(None), 0));
        // 念到一半停掉
        assert_eq!(S.open(|| sound(6)), Ok(Some(24_000)));
        assert_eq!(S.read(&mut b), 4);
        S.stop();
        assert_eq!(S.read(&mut b), 0);
    }

    /// 先給一塊（或連第一塊都沒有），再來就卡住的後端
    struct Stuck(usize);
    impl Read for Stuck {
        fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
            let n = std::mem::take(&mut self.0).min(b.len());
            if n == 0 {
                std::thread::sleep(Duration::from_secs(60));
            }
            Ok(n)
        }
    }

    // 念稿那條自己等後端的話，停了也要等它（最久兩分鐘），下一句沒聲音
    #[test]
    fn 停掉的那句卡在後端_馬上放開_下一句照念() {
        static S: Slot = Slot::new();
        let halt = || {
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_millis(200));
                S.stop();
            })
        };
        let quick = |t: Instant| assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        let mut b = [0u8; 4];
        // 卡在還沒回
        let (t, h) = (Instant::now(), halt());
        let got = S.open(|| {
            std::thread::sleep(Duration::from_secs(60));
            sound(6)
        });
        assert_eq!(got, Ok(None));
        quick(t);
        h.join().unwrap();
        // 卡在聲音到一半
        assert_eq!(
            S.open(|| Ok::<_, ()>((24_000, Box::new(Stuck(4)) as Sound))),
            Ok(Some(24_000))
        );
        assert_eq!(S.read(&mut b), 4);
        let (t, h) = (Instant::now(), halt());
        assert_eq!(S.read(&mut b), 0);
        quick(t);
        h.join().unwrap();
        assert_eq!(S.open(|| sound(6)), Ok(Some(24_000)));
        assert_eq!([S.read(&mut b), S.read(&mut b), S.read(&mut b)], [4, 2, 0]);
    }

    #[test]
    fn 後端停住太久_這句就算完了() {
        static S: Slot = Slot::new();
        let mut b = [0u8; 4];
        assert_eq!(
            S.open(|| Ok::<_, ()>((24_000, Box::new(Stuck(4)) as Sound))),
            Ok(Some(24_000))
        );
        assert_eq!(S.read(&mut b), 4);
        let t = Instant::now();
        assert_eq!(S.read(&mut b), 0);
        assert!(
            t.elapsed() >= STALL && t.elapsed() < STALL * 5,
            "{:?}",
            t.elapsed()
        );
    }

    // 剛收到一塊、還沒交出去就被停：那一塊也不能念出來
    #[test]
    fn 收到的那一瞬間停掉_那塊不交出去() {
        static S: Slot = Slot::new();
        struct Wait(mpsc::Receiver<()>);
        impl Read for Wait {
            fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
                Ok(self.0.recv().map_or(0, |()| b.len().min(4)))
            }
        }
        // 正好碰到「看停了沒」那一下就試不到，所以多跑幾次
        for _ in 0..5 {
            let (go, wait) = mpsc::channel();
            let got = S.open(move || Ok::<_, ()>((24_000, Box::new(Wait(wait)) as Sound)));
            assert_eq!(got, Ok(Some(24_000)));
            let read = std::thread::spawn(|| S.read(&mut [0u8; 4]));
            std::thread::sleep(Duration::from_millis(50));
            // 鎖拿著的時候那塊到了：讀的那條收下了，等著鎖要交出去
            S.with(|h| {
                go.send(()).unwrap();
                std::thread::sleep(Duration::from_millis(50));
                h.round += 1;
                h.sound = None;
            });
            assert_eq!(read.join().unwrap(), 0);
        }
    }

    #[test]
    fn 後端一直送_收到上限就停() {
        static S: Slot = Slot::new();
        let got = S.open(|| Ok::<_, ()>((24_000, Box::new(std::io::repeat(1)) as Sound)));
        assert_eq!(got, Ok(Some(24_000)));
        let (mut b, mut all) = (vec![0u8; 64 << 10], 0);
        loop {
            match S.read(&mut b) {
                0 => break,
                n => all += n,
            }
            assert!(all <= MOST, "{all}");
        }
        assert_eq!(all, MOST);
    }
}
