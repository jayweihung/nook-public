//! 語音對話的聲波：電腦、手機畫同一組直條。2026-12-26 從 nook `5efe775` 的 nook-draw voice.rs 搬來。
//!這裡只算每條多高（0–1），
//! 兩邊照自己的主題色畫圓角直條（同英語聽力的聲波圖）。建議顏色：聽、講用 accent，其他用 muted。
use crate::{motion, AvatarState};

/// 直條數（單數，中間那條是最新的音量）
pub const BARS: usize = 21;
/// 沒聲音時留一點點高，看得出聲波在那裡
pub const FLOOR: f32 = 0.06;
/// 音量每隔這麼久往外移一格（秒）
const STEP: f64 = 0.05;
const HALF: usize = BARS / 2;

/// 一個畫面留一份，每幀 [`Wave::step`] 一次
#[derive(Clone, Debug)]
pub struct Wave {
    /// [0] 最新
    heard: [f32; HALF + 1],
    bars: [f32; BARS],
    t: f64,
    acc: f64,
}

impl Default for Wave {
    fn default() -> Self {
        Wave {
            heard: [0.0; HALF + 1],
            bars: [FLOOR; BARS],
            t: 0.0,
            acc: 0.0,
        }
    }
}

impl Wave {
    /// `level`：這一刻的音量 RMS 0–1（聽＝麥克風、講＝正在播的），其他狀態不看。
    /// `dt`：離上一幀幾秒。中間大、往兩邊傳出去；想的時候一小波慢慢掃過；被插話、閒著很快收平。
    pub fn step(&mut self, state: AvatarState, level: f32, dt: f64) -> &[f32; BARS] {
        // 切到背景回來不用補
        let dt = if dt.is_finite() {
            dt.clamp(0.0, 0.5)
        } else {
            0.0
        };
        self.t += dt;
        let live = matches!(state, AvatarState::Listening | AvatarState::Speaking);
        if live {
            self.acc += dt;
            while self.acc >= STEP {
                self.acc -= STEP;
                self.heard.rotate_right(1);
            }
            self.heard[0] = motion::loudness(level);
        } else {
            // 上一段的聲音不帶到下一段
            self.heard = [0.0; HALF + 1];
            self.acc = 0.0;
        }
        let ease = (dt * 18.0).min(1.0) as f32;
        for (i, bar) in self.bars.iter_mut().enumerate() {
            let d = i.abs_diff(HALF);
            let want = match state {
                _ if live => self.heard[d] * (1.0 - d as f32 / (HALF as f32 + 4.0)),
                AvatarState::Thinking => {
                    // 1.4 秒從左掃到右
                    let at = (self.t / 1.4).fract() * (BARS as f64 + 6.0) - 3.0;
                    (0.3 * (1.0 - (i as f64 - at).abs() / 3.0).max(0.0)) as f32
                }
                _ => 0.0,
            };
            *bar += (FLOOR + (1.0 - FLOOR) * want - *bar) * ease;
        }
        &self.bars
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(v: &mut Wave, state: AvatarState, level: f32, secs: f64) -> [f32; BARS] {
        let mut out = [0.0; BARS];
        for _ in 0..(secs * 30.0).round() as usize {
            out = *v.step(state, level, 1.0 / 30.0);
        }
        out
    }

    #[test]
    fn follows_volume_from_the_middle_out() {
        let mut v = Wave::default();
        let loud = run(&mut v, AvatarState::Speaking, 0.3, 1.0);
        assert!(loud[HALF] > 0.8, "{loud:?}");
        assert!(loud[HALF] > loud[0]);
        assert_eq!(loud[0], loud[BARS - 1]);
        // 剛停聲：中間先平，外面還在
        let tail = run(&mut v, AvatarState::Speaking, 0.0, 0.2);
        assert!(tail[HALF] < tail[0], "{tail:?}");
    }

    #[test]
    fn flat_when_idle_or_interrupted() {
        let mut v = Wave::default();
        run(&mut v, AvatarState::Listening, 0.3, 1.0);
        let out = run(&mut v, AvatarState::Interrupted, 0.3, 0.3);
        assert!(out.iter().all(|b| *b < FLOOR + 0.02), "{out:?}");
        let out = run(&mut v, AvatarState::Idle, 1.0, 0.3);
        assert!(out.iter().all(|b| *b < FLOOR + 0.02), "{out:?}");
    }

    #[test]
    fn old_sound_is_dropped_and_long_gaps_are_capped() {
        let mut v = Wave::default();
        run(&mut v, AvatarState::Speaking, 0.3, 1.0);
        v.step(AvatarState::Thinking, 0.0, 1.0 / 30.0);
        assert_eq!(v.heard, [0.0; HALF + 1]);
        // 切到背景一小時回來：只算半秒
        let t = v.t;
        v.step(AvatarState::Listening, 0.3, 3600.0);
        assert_eq!(v.t - t, 0.5);
        assert!(v.acc < STEP);
    }

    #[test]
    fn thinking_moves_and_bad_input_stays_in_range() {
        let mut v = Wave::default();
        let a = run(&mut v, AvatarState::Thinking, 0.0, 0.5);
        let b = run(&mut v, AvatarState::Thinking, 0.0, 0.4);
        assert_ne!(a, b);
        for level in [f32::NAN, f32::INFINITY, -1.0, 9.0] {
            let out = run(&mut v, AvatarState::Speaking, level, 0.2);
            assert!(
                out.iter().all(|b| (0.0..=1.0).contains(b)),
                "{level} {out:?}"
            );
        }
        assert!(v
            .step(AvatarState::Speaking, 0.1, f64::NAN)
            .iter()
            .all(|b| !b.is_nan()));
    }
}
