//! 手機的念稿串流：Rust 拿到的聲音放這裡，Android 的喇叭一段一段來讀（`android/voice` 的 Speaker）。一次只有一句。

use std::io::Read;
use std::sync::Mutex;

/// 一句的聲音：s16le 單聲道
pub type Sound = Box<dyn Read + Send>;

#[derive(Default)]
struct Held {
    /// 每停一次加一：停掉之前去拿的那句，回來就丟
    round: u64,
    sound: Option<Sound>,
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

    /// 去拿一句（`get` 會連後端，不佔著鎖），回取樣率；拿的時候被停掉是 `Ok(None)`
    pub fn open<E>(&self, get: impl FnOnce() -> Result<(u32, Sound), E>) -> Result<Option<u32>, E> {
        let round = self.with(|h| {
            h.sound = None;
            h.round
        });
        let got = get();
        self.with(|h| {
            if h.round != round {
                return Ok(None);
            }
            let (rate, sound) = got?;
            h.sound = Some(sound);
            Ok(Some(rate))
        })
    }

    /// 接著讀；0 是這句完了、被停掉了、斷了
    pub fn read(&self, buf: &mut [u8]) -> usize {
        let Some((round, mut s)) = self.with(|h| Some((h.round, h.sound.take()?))) else {
            return 0;
        };
        let n = s.read(buf).unwrap_or(0);
        self.with(|h| {
            if h.round != round {
                return 0;
            }
            if n > 0 {
                h.sound = Some(s);
            }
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
}
