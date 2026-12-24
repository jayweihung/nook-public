//! 講完了沒：按一下說話之後，一段一段收 16kHz 單聲道的聲音，安靜夠久就說「講完了」。
//! 只看音量，跟著現場最安靜的時候調門檻；手機、電腦版共用。

use std::collections::VecDeque;
use std::io::{self, Read};
use std::ops::Range;

use crate::natasha::{rms, LISTEN_RATE};

/// 20 毫秒一格
pub(crate) const FRAME: usize = LISTEN_RATE as usize / 50;
/// 最近 2 秒（講話中間一定有空隙）
const FLOOR: usize = 100;
/// 安靜多久算講完：0.9 秒，句子中間換氣不會被切掉
const HUSH: usize = 45;
/// 按了 6 秒都沒人講話就算了
const NOBODY: usize = 300;
/// 送出去的前後各留 0.3 秒，字頭字尾才不會被切掉
const EDGE: usize = 15;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heard {
    /// 還沒開口
    Wait,
    Talk,
    /// 講完了
    Done,
    /// 一直沒人講話
    Nobody,
}

/// 現場多吵：最近 2 秒裡最小聲的那一格
#[derive(Default)]
pub(crate) struct Floor(VecDeque<f32>);

impl Floor {
    pub(crate) fn next(&mut self, v: f32) -> f32 {
        if self.0.len() == FLOOR {
            self.0.pop_front();
        }
        self.0.push_back(v);
        self.0.iter().copied().fold(f32::MAX, f32::min)
    }
}

#[derive(Default)]
pub struct Ear {
    /// 不滿一格的先留著
    rest: Vec<i16>,
    /// 收了幾格
    at: usize,
    lows: Floor,
    /// 最近幾格大不大聲，新的在最低位
    loud: u16,
    /// 開口、最後一次有聲音是第幾格
    first: Option<usize>,
    last: usize,
}

impl Ear {
    /// 再收一段，說現在怎樣；講完之後再收都是一樣的答案
    pub fn hear(&mut self, s: &[i16]) -> Heard {
        self.rest.extend_from_slice(s);
        let all = std::mem::take(&mut self.rest);
        let (frames, rest) = all.as_chunks::<FRAME>();
        for f in frames {
            if matches!(self.now(), Heard::Done | Heard::Nobody) {
                break;
            }
            self.frame(rms(f));
        }
        self.rest = rest.to_vec();
        self.now()
    }

    fn frame(&mut self, v: f32) {
        self.at += 1;
        let floor = self.lows.next(v);
        // 開口要明顯比現場大聲；一按就講的話還不知道現場多吵，所以門檻有上限
        let over = match self.first {
            None => (floor * 3.0).clamp(0.008, 0.06),
            Some(_) => (floor * 2.0).max(0.005),
        };
        self.loud = self.loud << 1 | u16::from(v > over);
        match self.first {
            // 0.2 秒裡有 0.12 秒大聲才算開口：碰到手機、敲一下桌子不算
            None if (self.loud & 0x3ff).count_ones() >= 6 => {
                self.first = Some(self.at.saturating_sub(10));
                self.last = self.at;
            }
            Some(_) if (self.loud & 0x1f).count_ones() >= 3 => self.last = self.at,
            _ => {}
        }
    }

    fn now(&self) -> Heard {
        match self.first {
            None if self.at >= NOBODY => Heard::Nobody,
            None => Heard::Wait,
            Some(_) if self.at - self.last >= HUSH => Heard::Done,
            Some(_) => Heard::Talk,
        }
    }

    /// 整段 `len` 個取樣裡，有人講話的是哪一段（前後各留一點）；沒人講話是空的
    pub fn span(&self, len: usize) -> Range<usize> {
        let Some(first) = self.first else {
            return 0..0;
        };
        let to = ((self.last + EDGE) * FRAME).min(len);
        (first.saturating_sub(EDGE) * FRAME).min(to)..to
    }
}

/// 念稿開頭的空白（常有半秒）不放：從第一個聽得到的聲音前面一點點開始，最多略過 1 秒
pub(crate) struct Prompt<R> {
    inner: R,
    /// 還沒交出去的；`None`＝已經開口，後面直接給
    head: Option<Vec<u8>>,
    /// 已經挑好要交出去的
    out: io::Cursor<Vec<u8>>,
    rate: usize,
}

impl<R: Read> Prompt<R> {
    pub(crate) fn new(inner: R, rate: u32) -> Self {
        Prompt {
            inner,
            head: Some(Vec::new()),
            out: io::Cursor::default(),
            rate: rate as usize,
        }
    }
}

impl<R: Read> Read for Prompt<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while let Some(head) = &mut self.head {
            let n = self.inner.read(buf)?;
            head.extend_from_slice(&buf[..n]);
            let on = (head.as_chunks::<2>().0.iter())
                .position(|b| i16::from_le_bytes(*b).unsigned_abs() > 330);
            if n > 0 && on.is_none() && head.len() < self.rate * 2 {
                continue;
            }
            // 前面留 60 毫秒：輕的子音才聽得到
            let from = on.map_or(0, |i| {
                i.min(self.rate).saturating_sub(self.rate * 3 / 50) * 2
            });
            self.out = io::Cursor::new(self.head.take().unwrap_or_default().split_off(from));
        }
        match self.out.read(buf)? {
            0 => self.inner.read(buf),
            n => Ok(n),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// 幾秒、多大聲（一格一格有高有低，像講話）
    pub(crate) fn voice(out: &mut Vec<i16>, secs: f32, amp: f32) {
        let n = (secs * LISTEN_RATE as f32) as usize;
        for i in 0..n {
            let t = i as f32 / LISTEN_RATE as f32;
            let shape = 0.15 + 0.85 * (t * 4.0 * std::f32::consts::PI).sin().abs();
            out.push(((t * 1200.0).sin() * amp * shape * 32767.0) as i16);
        }
    }

    /// 現場的底噪（假亂數，每次一樣）
    pub(crate) fn noise(s: &mut [i16], amp: f32) {
        let mut x = 7u32;
        for v in s {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let r = (x >> 16) as f32 / 32768.0 - 1.0;
            *v = v.saturating_add((r * amp * 32767.0) as i16);
        }
    }

    /// 0.1 秒一段餵進去，第一次說講完（或沒人）是第幾秒
    fn run(s: &[i16]) -> (Heard, f32, Ear) {
        let mut ear = Ear::default();
        let mut h = Heard::Wait;
        let mut t = 0.0;
        for c in s.chunks(1600) {
            h = ear.hear(c);
            t += c.len() as f32 / LISTEN_RATE as f32;
            if matches!(h, Heard::Done | Heard::Nobody) {
                break;
            }
        }
        (h, t, ear)
    }

    #[test]
    fn 講完安靜一下就送_中間換氣不切() {
        for floor in [0.0, 0.004, 0.02] {
            let mut s = vec![0; 16_000];
            voice(&mut s, 1.5, 0.3);
            s.extend(vec![0; 9_600]); // 換氣 0.6 秒
            voice(&mut s, 1.0, 0.3);
            s.extend(vec![0; 32_000]);
            noise(&mut s, floor);
            let (h, t, ear) = run(&s);
            assert_eq!(h, Heard::Done, "底噪 {floor}");
            // 4.1 秒講完，再安靜 0.9 秒
            assert!((4.8..5.3).contains(&t), "底噪 {floor}：{t}");
            let cut = ear.span(s.len()).len() as f32 / 16_000.0;
            assert!((3.3..3.9).contains(&cut), "底噪 {floor}：留 {cut} 秒");
        }
    }

    #[test]
    fn 一按就講也聽得到() {
        let mut s = Vec::new();
        voice(&mut s, 0.8, 0.3);
        s.extend(vec![0; 32_000]);
        noise(&mut s, 0.01);
        let (h, t, ear) = run(&s);
        assert_eq!(h, Heard::Done);
        assert!((1.5..2.1).contains(&t), "{t}");
        assert!(ear.span(s.len()).len() >= 12_800);
    }

    #[test]
    fn 沒人講話就算了_敲一下不算() {
        let mut s = vec![0; 16_000 * 8];
        s[40_000..40_900].fill(20_000); // 不到 0.06 秒的一聲
        noise(&mut s, 0.01);
        let (h, t, ear) = run(&s);
        assert_eq!(h, Heard::Nobody);
        assert!((5.9..6.2).contains(&t), "{t}");
        assert!(ear.span(s.len()).is_empty());
    }

    #[test]
    fn 念稿開頭的空白不放_聲音一個都不少() {
        let pcm = |quiet: usize| -> Vec<u8> {
            let mut s = vec![3i16; quiet];
            s.extend((0..5000).map(|i| 4000 + i as i16));
            s.iter().flat_map(|v| v.to_le_bytes()).collect()
        };
        let read = |b: Vec<u8>| {
            // 一次只給 777 個：切在半個取樣上也要對
            struct Bits(io::Cursor<Vec<u8>>);
            impl Read for Bits {
                fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
                    let n = b.len().min(777);
                    self.0.read(&mut b[..n])
                }
            }
            let mut out = Vec::new();
            Prompt::new(Bits(io::Cursor::new(b)), 16_000)
                .read_to_end(&mut out)
                .unwrap();
            out
        };
        let all = pcm(8000);
        assert_eq!(read(all.clone()), all[(8000 - 960) * 2..]);
        assert_eq!(read(pcm(100)), pcm(100), "本來就短的不動");
        // 空白超過 1 秒：只略過到 1 秒
        assert!(read(pcm(40_000)).len() >= pcm(24_000).len());
        assert_eq!(read(vec![0; 9000]), vec![0; 9000], "整段沒聲音照給");
    }
}
