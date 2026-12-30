//! 回音消除：她在念的時候也開著麥克風，把喇叭放出去、又被麥克風收回來的那份減掉，剩下他講的。
//! 用 WebRTC AEC3 的純 Rust 版（`sonora-aec3`）：喇叭到麥克風多慢、多大聲、房間怎麼響由它自己學。
//! 參考聲音只有 [`crate::Speaker`] 交給喇叭的那份，不錄整台電腦。聲音都只在記憶體，用完就丟。
//!
//! AEC3 分兩步：先減掉學得到的回音（`linear`），再把剩下的壓到聽不到（`quiet`）。第二步連他的聲音也會
//! 壓掉，剛開口那一兩秒幾乎不見，她就停不下來。所以自己選：剩下的跟減掉的差不多平常那麼少，是回音，
//! 用 `quiet`；比平常多，是他在講，用 `linear`。平常剩多少看喇叭和房間，邊聽邊學（`usual`）。

use std::collections::VecDeque;

use sonora_aec3::block::Block;
use sonora_aec3::block_processor::BlockProcessor;
use sonora_aec3::common::BLOCK_SIZE as N;
use sonora_aec3::config::EchoCanceller3Config;

use crate::Resample;
use common_voice::ear::FRAME;
use common_voice::speech::LISTEN_RATE;

/// 一秒幾塊（一塊 4 毫秒）、幾塊決定一次（20 毫秒，跟 [`common_voice::ear::FRAME`] 一樣）
const SEC: usize = LISTEN_RATE as usize / N;
const PART: usize = FRAME / N;
/// 房間的餘音：減掉的那份一格（20 毫秒）掉多少，0.8 秒掉 60 dB
const TAIL: f32 = 0.708;
/// 平常剩多少（dB）最少、最多當成多少；一格調多少（還沒學會時快一點），只有 3% 的回音會超過
const USUAL: (f32, f32) = (-4.0, 8.0);
const STEP: f32 = 0.1;
const QUICK: f32 = 6.0;
const OVER: f32 = 0.03;
/// 她真的有聲音；消完還聽得到（[`common_voice::live`] 會當成有人講話的一半）。都是平方
const SOUND: f32 = 0.003 * 0.003;
const LEAK: f32 = 0.01 * 0.01;
/// 學會了沒：看她出聲的最近 3 秒，漏出來的不到一成
const LEARN: usize = 150;
/// 學會過、只是對的地方換了（機器忙時麥克風掉了幾毫秒）：看 1 秒就好。這段不能聽他講話，越短越好
const AGAIN: usize = 50;

pub struct Echo {
    aec: BlockProcessor,
    /// 喇叭的取樣率（0：還沒開過）；換成 16kHz 前先抹平，不然高的音會折下來
    rate: u32,
    rs: Resample,
    wide: VecDeque<f32>,
    /// 還沒餵進去的，都是 16kHz
    far: Vec<f32>,
    near: Vec<f32>,
    low: [Low; 2],
    /// 喇叭放過了沒、麥克風來過了沒：麥克風來之前放的對不上，不要
    played: bool,
    began: bool,
    /// 這一秒看了幾塊、喇叭那份最少的時候還剩幾塊
    seen: usize,
    spare: usize,
    /// 這一格的：兩種結果，和剩下的、減掉的、喇叭的多大聲（平方，加起來的）
    quiet: Vec<f32>,
    linear: Vec<f32>,
    left: f32,
    gone: f32,
    loud: f32,
    /// 減掉的加上餘音
    tail: f32,
    /// 最近幾格有沒有比平常多，新的在最低位
    runs: u32,
    /// 平常剩多少（dB）
    usual: f32,
    /// 她出聲時最近每一塊有沒有漏出來
    leaks: VecDeque<bool>,
    ready: bool,
    /// 這個取樣率學會過
    knew: bool,
    /// 它對出來喇叭慢多久（毫秒）
    late: i32,
}

/// 去掉直流和很低的嗡嗡聲：會讓它學不好
#[derive(Default)]
struct Low(f32, f32);

impl Low {
    fn cut(&mut self, x: f32) -> f32 {
        self.1 = x - self.0 + 0.97 * self.1;
        self.0 = x;
        self.1
    }
}

impl Default for Echo {
    fn default() -> Echo {
        let mut c = EchoCanceller3Config::default();
        c.filter.export_linear_aec_output = true;
        Echo {
            aec: BlockProcessor::new(&c, LISTEN_RATE as usize, 1, 1),
            rate: 0,
            rs: Resample::new(LISTEN_RATE, LISTEN_RATE),
            wide: VecDeque::new(),
            far: Vec::new(),
            near: Vec::new(),
            low: Default::default(),
            played: false,
            began: false,
            seen: 0,
            spare: usize::MAX,
            quiet: Vec::new(),
            linear: Vec::new(),
            left: 0.0,
            gone: 0.0,
            loud: 0.0,
            tail: 0.0,
            runs: 0,
            usual: USUAL.0,
            leaks: VecDeque::new(),
            ready: false,
            knew: false,
            late: 0,
        }
    }
}

fn power(s: &[f32]) -> f32 {
    s.iter().map(|s| (s / 32768.0).powi(2)).sum::<f32>() / s.len() as f32
}

impl Echo {
    /// `far` 是喇叭剛放出去的（`rate` 是 0：喇叭還沒開過，沒有回音），`mic` 是麥克風剛收到的（16kHz）。
    /// 回消掉之後的（一次一格 20 毫秒），不滿一格的留到下一段；`None` 是消不了（取樣率不像話），不能再邊念邊聽
    pub fn clean(&mut self, far: &[f32], rate: u32, mic: &[i16]) -> Option<Vec<i16>> {
        if rate != 0 {
            if rate != self.rate {
                if !(8_000..=384_000).contains(&rate) {
                    return None;
                }
                (self.rate, self.ready, self.knew) = (rate, false, false);
                self.rs = Resample::new(rate, LISTEN_RATE);
                self.wide = vec![0.0; (rate / LISTEN_RATE).max(1) as usize].into();
                self.leaks.clear();
            }
            let k = self.wide.len() as f32;
            let flat: Vec<f32> = far
                .iter()
                .map(|&s| {
                    self.wide.pop_front();
                    self.wide.push_back(s);
                    self.low[0].cut(self.wide.iter().sum::<f32>() / k * 32768.0)
                })
                .collect();
            self.rs.run(&flat, &mut self.far);
        }
        self.near
            .extend(mic.iter().map(|&s| self.low[1].cut(s as f32)));
        if !self.began {
            self.began = !mic.is_empty();
            let keep = if self.began { self.near.len() } else { 0 };
            self.far.drain(..self.far.len().saturating_sub(keep));
        }
        let near = std::mem::take(&mut self.near);
        let (blocks, rest) = near.as_chunks::<N>();
        self.near = rest.to_vec();
        let mut out = Vec::with_capacity(near.len());
        let mut used = 0;
        for b in blocks {
            // 有幾塊一起來的（藍牙喇叭一次拿 0.1 秒）也一塊一塊配：兩邊一樣快，延遲才不會跳來跳去
            used += self.play(used);
            self.spare = self.spare.min((self.far.len() - used) / N);
            self.seen += 1;
            if self.seen >= SEC {
                // 兩邊的鐘快慢不一樣，喇叭那份一直多出來的，補進去
                for _ in 0..std::mem::replace(&mut self.spare, usize::MAX) {
                    used += self.play(used);
                }
                self.seen = 0;
            }
            self.block(b, &mut out);
        }
        self.far.drain(..used);
        Some(out)
    }

    /// 已經學會她的聲音怎麼繞回來：剛開始念的那幾秒還不會，那時不能聽（[`common_voice::live::Live::learning`]）
    pub fn ready(&self) -> bool {
        self.ready
    }

    /// 餵一塊喇叭的（從 `at` 起），回用掉幾個。喇叭還沒放過就餵安靜的；放過之後晚到的不補，補了會對不上
    fn play(&mut self, at: usize) -> usize {
        let mut b = Block::new(1, 1);
        let f = self.far.get(at..at + N);
        self.played |= f.is_some();
        if let Some(f) = f {
            b.view_mut(0, 0).copy_from_slice(f);
            self.loud += power(f);
        } else if self.played {
            return 0;
        }
        self.aec.buffer_render(&b);
        if f.is_some() {
            N
        } else {
            0
        }
    }

    fn block(&mut self, mic: &[f32; N], out: &mut Vec<i16>) {
        let (mut quiet, mut linear) = (Block::new(1, 1), Block::new(1, 1));
        quiet.view_mut(0, 0).copy_from_slice(mic);
        let full = mic.iter().any(|s| s.abs() > 32_000.0);
        (self.aec).process_capture(false, full, Some(&mut linear), &mut quiet);
        let (quiet, linear) = (quiet.view(0, 0), linear.view(0, 0));
        self.left += power(linear);
        self.gone += (mic.iter().zip(linear))
            .map(|(m, l)| ((m - l) / 32768.0).powi(2))
            .sum::<f32>()
            / N as f32;
        self.quiet.extend_from_slice(quiet);
        self.linear.extend_from_slice(linear);
        if self.quiet.len() == FRAME {
            let s = self.pick();
            out.extend(s.iter().map(|s| s.clamp(-32768.0, 32767.0) as i16));
        }
    }

    /// 這一格用哪一種，順便學平常剩多少
    fn pick(&mut self) -> Vec<f32> {
        let of = |v: &mut f32| std::mem::take(v) / PART as f32;
        let (left, gone, loud) = (of(&mut self.left), of(&mut self.gone), of(&mut self.loud));
        let (quiet, linear) = (
            std::mem::take(&mut self.quiet),
            std::mem::take(&mut self.linear),
        );
        // 對的地方換了（兩邊的鐘快慢不同，久了會差一塊），前面學的對不上：重學
        let late = self.aec.get_metrics().delay_ms;
        if std::mem::replace(&mut self.late, late) != late {
            self.ready = false;
            self.leaks.clear();
        }
        self.tail = gone.max(self.tail * TAIL);
        let more = 10.0 * ((left + 1e-9) / (self.tail + 1e-7)).log10() > self.usual;
        self.runs = self.runs << 1 | u32::from(more);
        // 一格的多半是她的字尾，三格裡有兩格才是他在講
        let his = (self.runs & 0b111).count_ones() >= 2;
        let s = if his { linear } else { quiet };
        if loud > SOUND {
            if left > LEAK {
                let step = if self.ready { STEP } else { STEP * QUICK };
                self.usual += step * if more { 1.0 - OVER } else { -OVER };
                self.usual = self.usual.clamp(USUAL.0, USUAL.1);
            }
            if !self.ready {
                self.leaks.push_back(power(&s) > LEAK);
                let n = if self.knew { AGAIN } else { LEARN };
                if self.leaks.len() > n {
                    self.leaks.pop_front();
                    self.ready = self.leaks.iter().filter(|l| **l).count() * 10 <= n;
                    self.knew |= self.ready;
                }
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use common_voice::live::{Event, Hers, Live, Slips};
    use common_voice::speech::rms;

    /// 像講話的聲音：一個一個音節，長短、高低、母音、大小聲都不一樣，前面有氣音，偶爾停一下。
    /// 太規律的（一秒剛好四下）對不出慢多久，跟真的講話不像
    fn voice(secs: f32, rate: u32, pitch: f32, seed: u32) -> Vec<f32> {
        let mut x = seed;
        let mut rnd = move || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as f32 / u32::MAX as f32
        };
        let (n, mut ph) = ((secs * rate as f32) as usize, 0.0f32);
        let mut out = Vec::with_capacity(n + rate as usize);
        while out.len() < n {
            let len = ((0.12 + 0.18 * rnd()) * rate as f32) as usize;
            let loud = if rnd() < 0.15 {
                0.0
            } else {
                0.06 + 0.1 * rnd()
            };
            let f = pitch * (0.85 + 0.3 * rnd());
            let vowel: [f32; 12] = std::array::from_fn(|h| rnd() / (1.0 + h as f32 * 0.3));
            for i in 0..len {
                let t = i as f32 / len as f32;
                ph = (ph + f * (1.0 + 0.1 * t) / rate as f32).fract();
                let tone: f32 = (vowel.iter().zip(1..))
                    .map(|(v, h)| v * (std::f32::consts::TAU * ph * h as f32).sin())
                    .sum();
                let hiss = (rnd() - 0.5) * if t < 0.25 { 2.0 } else { 0.1 };
                out.push(loud * (std::f32::consts::PI * t).sin() * (tone + hiss));
            }
        }
        out.truncate(n);
        out
    }

    /// 喇叭放 `far`、麥克風收到的（慢 `late` 秒、`gain` 倍、房間再響兩下）
    fn room(far: &[f32], rate: u32, late: f32, gain: f32) -> Vec<f32> {
        let mut one = Vec::new();
        crate::Resample::new(rate, LISTEN_RATE).run(far, &mut one);
        let at = |i: usize, s: f32, g: f32| {
            let d = ((late + s) * LISTEN_RATE as f32) as usize;
            i.checked_sub(d).and_then(|i| one.get(i)).unwrap_or(&0.0) * g * gain
        };
        (0..one.len())
            .map(|i| at(i, 0.0, 1.0) + at(i, 0.013, 0.4) + at(i, 0.041, 0.2))
            .collect()
    }

    /// 照 [`crate::mic::Talk`] 那樣一段一段來：喇叭一次給 `burst` 秒的，麥克風 40 毫秒一段。
    /// 回第幾秒學會、學會後小了幾 dB、有什麼事
    fn run(
        far: &[f32],
        rate: u32,
        burst: f32,
        hers: &[f32],
        mine: &[f32],
    ) -> (f32, f32, Vec<(f32, Event)>) {
        let (mut e, live) = (Echo::default(), Live::open(true, &Slips::default()));
        let (mut mic, mut out, mut given) = (Vec::new(), Vec::new(), 0);
        let (mut ready, mut events) = (f32::MAX, Vec::new());
        let burst = (burst * rate as f32) as usize;
        for (i, h) in hers.chunks(640).enumerate() {
            let played = (i + 1) * rate as usize / 25;
            let to = (played.div_ceil(burst) * burst).min(far.len());
            let f = &far[given..to];
            given = to;
            let m: Vec<i16> = (h.iter().enumerate())
                .map(|(j, s)| s + mine.get(i * 640 + j).unwrap_or(&0.0))
                .map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16)
                .collect();
            let s = e.clean(f, rate, &m).unwrap();
            let t = i as f32 * 0.04;
            live.learning(!e.ready());
            if e.ready() {
                ready = ready.min(t);
                mic.extend(m);
                out.extend(&s);
            }
            if let Some(e) = live.hear(&s, Hers::Speaking).unwrap().event {
                events.push((t, e));
            }
        }
        (ready, db(&mic, &out), events)
    }

    /// 小了幾 dB
    fn db(before: &[i16], after: &[i16]) -> f32 {
        20.0 * (rms(before) / rms(after).max(1e-6)).log10()
    }

    // mutation：clean 直接回麥克風原來的 → 一直學不會；ready 一開始就 true → 開頭就被自己打斷
    #[test]
    fn 只有她在念_消得掉_不會打斷自己() {
        // 喇叭的取樣率、一次給多久、多慢、多大聲
        for (rate, burst, late, gain) in [
            (48_000, 0.01, 0.03, 0.3),
            (44_100, 0.02, 0.08, 0.8),
            (48_000, 0.1, 0.2, 0.6),
        ] {
            let far = voice(14.0, rate, 210.0, 3);
            let (ready, d, e) = run(&far, rate, burst, &room(&far, rate, late, gain), &[]);
            assert!(ready < 6.0, "{rate}：{ready} 秒才學會");
            assert!(d > 30.0, "{rate} 只消了 {d:.1} dB");
            assert_eq!(e, [], "{rate} {burst} {late} {gain}");
        }
    }

    #[test]
    fn 她在念時他開口_聽得到_很快停() {
        let far = voice(14.0, 48_000, 210.0, 3);
        let mut mine = vec![0.0; 10 * LISTEN_RATE as usize];
        mine.extend(voice(4.0, LISTEN_RATE, 120.0, 11).iter().map(|s| s * 0.5));
        let e = run(&far, 48_000, 0.01, &room(&far, 48_000, 0.05, 0.4), &mine).2;
        let cut = e.iter().find(|e| e.1 == Event::Cut).expect("沒停").0;
        assert!((10.0..12.0).contains(&cut), "{e:?}");
    }

    // mutation：pick 一律用 quiet、不看餘音、一格就算、usual 不學
    #[test]
    fn 剩得比平常多才是他在講_連著幾格才算() {
        // 剩下的、減掉的多大聲（0–1）；回用的是不是 linear
        let pick = |e: &mut Echo, left: f32, gone: f32| {
            let of = |v: f32| v * v * PART as f32;
            (e.left, e.gone, e.loud) = (of(left), of(gone), of(0.1));
            (e.quiet, e.linear) = (vec![0.0; FRAME], vec![1.0; FRAME]);
            e.pick()[0] == 1.0
        };
        let mut e = Echo::default();
        assert!(![0; 5].map(|_| pick(&mut e, 0.02, 0.1)).contains(&true));
        // 她一句念完：減掉的先沒了，房間的餘音還在
        assert!(![0; 5].map(|_| pick(&mut e, 0.01, 0.0)).contains(&true));
        assert_eq!([0; 3].map(|_| pick(&mut e, 0.1, 0.1)), [false, true, true]);

        // 喇叭破音，平常就剩很多：一陣子之後就不算他在講，他講更大聲還是聽得到
        let mut e = Echo::default();
        let loud = [0; 300].map(|_| pick(&mut e, 0.1, 0.1));
        assert!(loud[2] && !loud[299]);
        assert_eq!([0; 3].map(|_| pick(&mut e, 0.3, 0.1)), [false, true, true]);
    }

    // mutation：AGAIN 改回 150 → 聽不到三秒多
    #[test]
    fn 麥克風中間掉了一小段_很快又聽得到他() {
        for (seed, late) in [(3, 0.08), (5, 0.08), (9, 0.03), (9, 0.08)] {
            for gap in [0.004, 0.02] {
                let far = voice(16.0, 48_000, 210.0, seed);
                let mut hers = room(&far, 48_000, late, 0.5);
                // 第 8 秒掉了 gap 秒：後面的都早到
                let at = 8 * LISTEN_RATE as usize;
                hers.drain(at..at + (gap * LISTEN_RATE as f32) as usize);
                let (mut e, mut deaf, mut last) = (Echo::default(), 0, false);
                for (i, h) in hers.chunks(640).enumerate() {
                    let f = &far[i * 1920..((i + 1) * 1920).min(far.len())];
                    let m: Vec<i16> = h.iter().map(|s| (s * 32767.0) as i16).collect();
                    e.clean(f, 48_000, &m).unwrap();
                    last = e.ready();
                    deaf += u32::from(i >= 200 && !last);
                }
                let deaf = deaf as f32 * 0.04;
                assert!(last && deaf < 2.5, "{seed} {late} {gap}：{deaf} 秒聽不到");
            }
        }
    }

    // 戴耳機：麥克風收不到她，一樣學得會，他開口就停
    #[test]
    fn 戴耳機_一點回音都沒有_也聽得到() {
        let far = voice(14.0, 48_000, 210.0, 3);
        let mut mine = vec![0.0; 10 * LISTEN_RATE as usize];
        mine.extend(voice(3.0, LISTEN_RATE, 120.0, 11));
        let (ready, _, e) = run(&far, 48_000, 0.01, &room(&far, 48_000, 0.0, 0.0), &mine);
        assert!(ready < 5.0, "{ready}");
        let cut = e.iter().find(|e| e.1 == Event::Cut).expect("沒停").0;
        assert!((10.0..11.5).contains(&cut), "{e:?}");
    }

    #[test]
    fn 她沒在念_他講的照樣聽得清楚() {
        let mine = voice(6.0, LISTEN_RATE, 120.0, 11);
        let mic: Vec<i16> = mine.iter().map(|s| (s * 32767.0) as i16).collect();
        for far in [vec![0.0; 6 * 48_000], Vec::new()] {
            let mut e = Echo::default();
            let rate = if far.is_empty() { 0 } else { 48_000 };
            let mut out = Vec::new();
            for (i, m) in mic.chunks(640).enumerate() {
                let f = far.get(i * 1920..(i + 1) * 1920).unwrap_or(&[]);
                out.extend(e.clean(f, rate, m).unwrap());
            }
            let d = db(&mic, &out);
            assert!(d.abs() < 3.0, "{d}");
        }
    }

    #[test]
    fn 取樣率接不上就說消不了() {
        let mut e = Echo::default();
        assert!(e.clean(&[0.0; 100], 4_000, &[0; 640]).is_none());
        assert!(e.clean(&[0.0; 100], 44_100, &[0; 640]).is_some());
    }
}
