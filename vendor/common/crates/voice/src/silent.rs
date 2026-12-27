//! 麥克風開著卻一點聲音都沒有：靜音鍵、權限沒開、選到收不到音的那支、USB 麥克風自己當掉，系統照樣給一串 0。
//! 正常的麥克風再安靜也有底噪。電腦版 voice-cpal 另外開一支對照、試著重開；手機只有一支，看 [`Dead::alone`]

use std::time::Duration;

use crate::speech;

/// 一般的麥克風這麼大聲（RMS）一定算有人在講
pub const LOUD: f32 = 0.01;

/// 手機沒有另一支可以對照，去雜音也可能剛好減成 0：系統沒說的要等這麼久才說沒聲音
pub const ALONE: Duration = Duration::from_secs(10);

/// 有沒有聲音進來。聊到一半才變成這樣的也要說（#1318）；沒人講話就送全 0 的耳機沒有底噪，不算壞
#[derive(Debug, Default)]
pub struct Dead {
    /// 有過聲音
    pub heard: bool,
    /// 連著幾個都是 0
    pub n: usize,
    /// 現在要說沒聲音
    pub said: bool,
    pub floor: Floor,
}

/// 這支麥克風安靜時有沒有底噪：連著 1 秒小聲、又不是 0
#[derive(Debug, Default)]
pub struct Floor {
    n: usize,
    pub has: bool,
}

impl Floor {
    pub fn hear(&mut self, pcm: &[i16]) {
        if !pcm.is_empty() {
            let low = some(pcm) && speech::rms(pcm) < LOUD;
            self.n = if low { self.n + pcm.len() } else { 0 };
            self.has |= self.n >= speech::LISTEN_RATE as usize;
        }
    }
}

/// 不是全 0
pub fn some(pcm: &[i16]) -> bool {
    pcm.iter().any(|s| s.unsigned_abs() > 1)
}

impl Dead {
    /// 這麼久都是 0 才說
    pub const S: Duration = Duration::from_secs(2);

    /// 現在要不要說沒聲音；聽到過的由叫的人對照過再決定（[`Dead::gone`]）
    pub fn hear(&mut self, pcm: &[i16]) -> bool {
        self.count(pcm);
        self.said |= !self.heard && self.still(Self::S);
        self.said
    }

    /// 只有這一支、沒得對照的（手機）。`off`：系統說這個 App 現在收不到音
    pub fn alone(&mut self, pcm: &[i16], off: bool) -> bool {
        self.count(pcm);
        self.said |= off && self.n > 0 || (!self.heard || self.floor.has) && self.still(ALONE);
        self.said
    }

    fn count(&mut self, pcm: &[i16]) {
        self.floor.hear(pcm);
        if some(pcm) {
            self.alive();
        } else {
            self.n += pcm.len();
        }
    }

    /// 連著這麼久都是 0
    pub fn still(&self, long: Duration) -> bool {
        self.n as f32 >= long.as_secs_f32() * speech::LISTEN_RATE as f32
    }

    /// 連著全是 0，還不能說壞了：可能是，也可能這支安靜時本來就這樣
    pub fn unsure(&self) -> bool {
        !self.said && self.still(Self::S)
    }

    /// 麥克風是好的
    pub fn alive(&mut self) {
        (self.heard, self.said, self.n) = (true, false, 0);
    }

    /// 有過聲音，後來沒了：有聲音進來之前都算
    pub fn gone(&mut self) {
        self.said = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // mutation：不看 off → 系統關掉的要等 10 秒；off 不看 n → 有聲音也說沒有；拿掉 floor.has → 送全 0 的耳機誤報；
    // ALONE 改 2 秒 → 去雜音減光的誤報；unsure 不看 said → 說了沒聲音又說不確定
    #[test]
    fn 手機_系統說收不到就馬上說_不然等久一點_送全零的不誤報() {
        let (zero, low, loud) = (vec![0i16; 1600], vec![20i16; 1600], vec![3000i16; 1600]);
        let run = |d: &mut Dead, s: &[i16], n: usize, off: bool| {
            (0..n).map(|_| d.alone(s, off)).fold(false, |_, x| x)
        };
        // 有底噪的
        let mut d = Dead::default();
        assert!(!run(&mut d, &low, 15, false) && d.floor.has);
        assert!(!run(&mut d, &zero, 19, false) && !d.unsure());
        assert!(!run(&mut d, &zero, 80, false) && d.unsure());
        assert!(run(&mut d, &zero, 1, false) && !d.unsure());
        assert!(!run(&mut d, &low, 1, false));
        assert!(run(&mut d, &zero, 1, true), "系統說的");
        assert!(run(&mut d, &zero, 1, false), "有聲音之前都算");
        assert!(!run(&mut d, &low, 1, true), "有聲音就不算");
        // 講話才有聲音、安靜就送全 0 的耳機
        let mut d = Dead::default();
        assert!(!run(&mut d, &loud, 5, false));
        assert!(!run(&mut d, &zero, 19, false) && !d.unsure());
        assert!(!run(&mut d, &zero, 600, false) && d.unsure());
        // 一開就沒有
        assert!(run(&mut Dead::default(), &zero, 100, false));
    }
}
