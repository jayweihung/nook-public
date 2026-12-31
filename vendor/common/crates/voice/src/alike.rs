//! 她在念時停下來聽到的那一段，是不是她自己從喇叭繞回來的（#1488）：回音消不乾淨時，聽寫會把漏回來的聲音聽成通順的短句。
//! 比的是音量起伏：漏回來的跟她晚一點（0.4 秒內）放出去的一起大、一起小，他講的不會。
//! 只看每 20 毫秒多大聲，不碰聲音；門檻是用合成聲音量的：回音擋掉約六成，他真的講的短句誤擋約 1.2%，長句沒有。

use std::collections::VecDeque;

/// 停的那格往前：這一段從哪裡起、再多看多少（少看的話短句會誤擋）、她放的還要更早（聲音晚到）
const HEAD: usize = 31;
const MORE: usize = 25;
const LATE: usize = 20;
/// 停的那格往前一共要留幾格
const BACK: usize = HEAD + MORE + LATE;
/// 這一段最後有聲音那格之後多看幾格
const TAIL: usize = 10;
/// 她真的停下來之後還有聲音這麼久（0.6 秒）就是他在講
const ALONE: usize = 30;
/// 停了這麼久還在講的不用再記：早就超過 [`ALONE`]
const MOST: usize = 3 * 50;
/// 小於這麼大聲的當成一樣安靜，取對數才不會放大底噪
const HUSH: f32 = 0.004;

/// 最近每格聽到多大聲、她放多大聲；她停下來那句接著記到講完
#[derive(Default)]
pub(crate) struct Trace {
    v: VecDeque<(f32, f32)>,
    /// 在哪一格停的
    cut: Option<usize>,
}

impl Trace {
    pub(crate) fn push(&mut self, heard: f32, played: f32) {
        match self.cut {
            None if self.v.len() > BACK => {
                self.v.pop_front();
            }
            Some(c) if self.v.len() > c + MOST => return,
            _ => {}
        }
        self.v.push_back((heard, played));
    }

    /// 剛停在這一格
    pub(crate) fn cut(&mut self) {
        self.cut = Some(self.v.len().saturating_sub(1));
    }

    /// 這一句講完了，從頭再記
    pub(crate) fn done(&mut self) {
        self.cut = None;
        let old = self.v.len().saturating_sub(BACK + 1);
        self.v.drain(..old);
    }

    /// 停了之後第 `after` 格是最後一次有聲音：這一段有多像、算不算她的。沒停下來、麥克風剛開還不夠久的不判
    pub(crate) fn alike(&self, after: usize) -> Option<(f32, bool)> {
        let cut = self.cut.filter(|&c| c >= HEAD + MORE)?;
        let last = cut + after;
        if last >= self.v.len() {
            return None;
        }
        let (heard, played): (Vec<f32>, Vec<f32>) = self.v.iter().copied().unzip();
        Some(judge(&heard, &played, cut, last))
    }
}

/// （像幾成，算不算她的）
pub(crate) fn judge(heard: &[f32], played: &[f32], cut: usize, last: usize) -> (f32, bool) {
    let (a, b) = (cut - HEAD, (last + TAIL).min(heard.len()));
    let log = |v: &[f32]| v.iter().map(|x| x.max(HUSH).ln()).collect::<Vec<_>>();
    let (h, p) = (log(heard), log(played));
    let near = most(heard, played, a, b);
    // 她真的沒聲音是哪一格起（停的那格之後，App 還會再放一小段）
    let stop = (played.iter().rposition(|&x| x > 0.0)).map_or(cut, |i| (i + 1).max(cut));
    let hers = near > 0.75
        && most(&h, &p, a, b) > 0.7
        && most(&h, &p, a - MORE, b) > 0.6
        && last < stop + ALONE;
    (near, hers)
}

/// 聽到的 `a..b` 跟她早 0 到 [`LATE`] 格放的，最像有多像（相關係數）；其中一邊沒有起伏就是不像
fn most(heard: &[f32], played: &[f32], a: usize, b: usize) -> f32 {
    (0..=LATE.min(a))
        .filter_map(|k| corr(&heard[a..b], &played[a - k..b - k]))
        .fold(-1.0, f32::max)
}

fn corr(x: &[f32], y: &[f32]) -> Option<f32> {
    let n = x.len() as f32;
    let (mx, my) = (x.iter().sum::<f32>() / n, y.iter().sum::<f32>() / n);
    let (mut xy, mut xx, mut yy) = (0.0, 0.0, 0.0);
    for (x, y) in x.iter().zip(y) {
        let (x, y) = (x - mx, y - my);
        (xy, xx, yy) = (xy + x * y, xx + x * x, yy + y * y);
    }
    let s = (xx * yy).sqrt();
    (s > 1e-9).then(|| xy / s)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// 合成聲音算出來的音量（她念的稿、四國語言的短句，都不是真人），一行一組：
    /// 是不是她的、停在哪、最後有聲音是哪格、三個像不像、聽到的、她放的（萬分之幾）
    const CASES: &str = include_str!("alike.txt");

    pub(crate) struct Case {
        pub hers: bool,
        pub cut: usize,
        pub last: usize,
        like: [f32; 3],
        pub heard: Vec<f32>,
        pub played: Vec<f32>,
    }

    pub(crate) fn cases() -> Vec<Case> {
        let nums = |s: &str| -> Vec<f32> { s.split(' ').map(|x| x.parse().unwrap()).collect() };
        (CASES.lines().filter(|l| !l.starts_with('#')))
            .map(|l| {
                let f: Vec<&str> = l.split('|').collect();
                Case {
                    hers: f[0] == "回音",
                    cut: f[1].parse().unwrap(),
                    last: f[2].parse().unwrap(),
                    like: nums(f[3]).try_into().unwrap(),
                    heard: nums(f[4]).iter().map(|x| x / 1e4).collect(),
                    played: nums(f[5]).iter().map(|x| x / 1e4).collect(),
                }
            })
            .collect()
    }

    #[test]
    fn 量好的二十四組_像不像和判斷都一樣() {
        let all = cases();
        assert_eq!(all.len(), 24);
        for (i, c) in all.iter().enumerate() {
            let (a, b) = (c.cut - HEAD, (c.last + TAIL).min(c.heard.len()));
            let log = |v: &[f32]| v.iter().map(|x| x.max(HUSH).ln()).collect::<Vec<_>>();
            let (h, p) = (log(&c.heard), log(&c.played));
            let got = [
                most(&c.heard, &c.played, a, b),
                most(&h, &p, a, b),
                most(&h, &p, a - MORE, b),
            ];
            for (g, w) in got.iter().zip(c.like) {
                assert!((g - w).abs() < 0.001, "第 {i} 組：{got:?}，要 {:?}", c.like);
            }
            assert_eq!(
                judge(&c.heard, &c.played, c.cut, c.last).1,
                c.hers,
                "第 {i} 組"
            );
        }
    }

    /// 一格一格進來：前面多聊了多久都一樣；剛開麥克風、沒給她放多大聲的不判；她停了他還在講的不是她
    #[test]
    fn 一格一格記_不夠久不判_她停了還在講就是他() {
        let one = |c: &Case, before: usize, skip: usize, played: bool| {
            let mut t = Trace::default();
            for i in 0..before {
                t.push(0.002 + i as f32 * 1e-6, 0.1);
            }
            for (i, (&h, &p)) in c.heard.iter().zip(&c.played).enumerate().skip(skip) {
                t.push(h, if played { p } else { 0.0 });
                if i == c.cut {
                    t.cut();
                }
            }
            let got = t.alike(c.last - c.cut);
            t.done();
            assert!(t.v.len() <= BACK + 1 && t.alike(0).is_none(), "講完就不留");
            got
        };
        for c in cases() {
            assert_eq!(one(&c, 0, 0, true).unwrap().1, c.hers);
            assert_eq!(one(&c, 500, 0, true).unwrap().1, c.hers);
            assert_eq!(one(&c, 0, c.cut - HEAD - MORE + 1, true), None);
            assert!(!one(&c, 0, 0, false).unwrap().1);
        }
        let c = cases().into_iter().find(|c| c.hers).unwrap();
        let (mut h, mut p) = (c.heard.clone(), c.played.clone());
        let end = c.last + ALONE;
        h.resize(end + TAIL, c.heard[c.last]);
        p.resize(end + TAIL, 0.0);
        assert!(!judge(&h, &p, c.cut, end).1);
        // 停之前那半秒聽到的跟她放的對不起來（旁邊本來就有別的聲音）：後面剛好像也不算
        let mut h = c.heard.clone();
        for (i, x) in h[c.cut - HEAD - MORE..c.cut - HEAD].iter_mut().enumerate() {
            *x = if i % 6 < 3 { 0.2 } else { HUSH };
        }
        assert!(
            judge(&h, &c.played, c.cut, c.last).0 > 0.75 && !judge(&h, &c.played, c.cut, c.last).1
        );
    }

    /// 三個像不像都要過：下面兩組各只有一個不過
    #[test]
    fn 只有音量像_或只有取對數像_都不算她的() {
        let (cut, last) = (60, 70);
        let wave = |i: usize, m: usize| 0.02 + 0.02 * ((i * i * m) % 7) as f32;
        let three = |heard: &[f32], played: &[f32]| {
            let log = |v: &[f32]| v.iter().map(|x| x.max(HUSH).ln()).collect::<Vec<_>>();
            let (h, p) = (log(heard), log(played));
            let (a, b) = (cut - HEAD, last + TAIL);
            let near = most(heard, played, a, b);
            assert!(!judge(heard, played, cut, last).1);
            (
                near > 0.75,
                most(&h, &p, a, b) > 0.7,
                most(&h, &p, a - MORE, b) > 0.6,
            )
        };
        // 他拍一下桌子：一格很大聲，其他都跟她一樣
        let played: Vec<f32> = (0..90).map(|i| wave(i, 3)).collect();
        let mut heard: Vec<f32> = played.iter().map(|x| x * 0.3).collect();
        heard[50] = 0.5;
        assert_eq!(three(&heard, &played), (false, true, true));
        // 前面是她，後半換他講，中間剛好有一格兩邊都很大聲
        let mut played = played;
        let mut heard: Vec<f32> = played.iter().map(|x| x * 0.3).collect();
        for (i, h) in heard.iter_mut().enumerate().take(80).skip(56) {
            *h = wave(i + 2, 3) * 0.3;
        }
        (played[45], heard[45]) = (0.9, 0.27);
        assert_eq!(three(&heard, &played), (true, false, true));
    }
}
