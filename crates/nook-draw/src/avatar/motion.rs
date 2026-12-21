//! Natasha 的動作規則：照網頁 `frontend/app/src/components/agent-stage/avatarMotion.ts` 逐條搬，數值照抄。
//! 純函式，畫面每幀問一次。跟網頁不同的只有嘴：Nook 有真的聲音，嘴張多大照播放音量（App 每 1/30 秒給 RMS），
//! 嘴型照正在念的字；沒有聲音的（老師講課）用 [`silent_level`] 照字幕。網頁的 stateOf 不搬：狀態由 App 直接給。

/// App 給的狀態（介面 §①）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AvatarState {
    Idle,
    /// 按住說話中
    Listening,
    /// 放開、等後端回
    Thinking,
    /// TTS 播放中
    Speaking,
}

impl AvatarState {
    /// App 傳的字（idle、listening、thinking、speaking）→ 狀態；不認得的當閒著
    pub fn parse(s: &str) -> AvatarState {
        match s {
            "listening" => AvatarState::Listening,
            "thinking" => AvatarState::Thinking,
            "speaking" => AvatarState::Speaking,
            _ => AvatarState::Idle,
        }
    }
}

/// 後端回話開頭的〔…〕，值照後端 `services/stage_mood.py` 的 MOODS
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood {
    Happy,
    Playful,
    Serious,
    Worried,
    Surprised,
}

impl Mood {
    /// 後端的字 → Mood；不認得的回 None（照原本的臉）
    pub fn parse(s: &str) -> Option<Mood> {
        Some(match s {
            "happy" => Mood::Happy,
            "playful" => Mood::Playful,
            "serious" => Mood::Serious,
            "worried" => Mood::Worried,
            "surprised" => Mood::Surprised,
            _ => return None,
        })
    }
}

/// VRM 內建的嘴型（VRMC_vrm expressions.preset 的名字）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mouth {
    Aa,
    Ih,
    Ou,
    Ee,
    Oh,
}
pub const MOUTHS: [Mouth; 5] = [Mouth::Aa, Mouth::Ih, Mouth::Ou, Mouth::Ee, Mouth::Oh];

impl Mouth {
    pub fn preset(self) -> &'static str {
        match self {
            Mouth::Aa => "aa",
            Mouth::Ih => "ih",
            Mouth::Ou => "ou",
            Mouth::Ee => "ee",
            Mouth::Oh => "oh",
        }
    }
}

/// 中文大約一秒 6–9 個字
pub const CHARS_PER_S: f64 = 8.0;
/// 音量低於這個當成沒聲音、閉嘴（RMS 0–1）
pub const SILENCE: f32 = 0.02;
/// RMS 放大到嘴張開的倍數：說話的 RMS 多在 0.1–0.3，乘 3 大約張到 0.3–0.9
const LEVEL_GAIN: f32 = 3.0;

fn is_pause(c: char) -> bool {
    c.is_whitespace() || "，。、！？；：,.!?;:…—「」『』（）()".contains(c)
}

/// 現在嘴巴是哪個形、開多大（0–1）。words＝正在念的那句；t＝這句開始念了幾秒；level＝播放中的 RMS。
/// 沒聲音就閉嘴。形照字輪：跳過標點（有聲音時標點不該閉嘴，聲音停了自然會閉）。
pub fn mouth_at(words: &str, t: f64, level: f32) -> Option<(Mouth, f32)> {
    if level < SILENCE || t < 0.0 {
        return None;
    }
    let chars: Vec<char> = words.chars().filter(|&c| !is_pause(c)).collect();
    let open = (level * LEVEL_GAIN).min(1.0);
    let shape = match chars.len() {
        0 => Mouth::Aa,
        n => MOUTHS[chars[(t * CHARS_PER_S) as usize % n] as usize % MOUTHS.len()],
    };
    Some((shape, open))
}

/// 沒有聲音、只有字幕時給 [`mouth_at`] 的音量：照網頁 mouthAt，一個字張開再合上、標點閉嘴
pub fn silent_level(words: &str, t: f64) -> f32 {
    let chars: Vec<char> = words.chars().collect();
    let at = t * CHARS_PER_S;
    if chars.is_empty() || t < 0.0 || is_pause(chars[at as usize % chars.len()]) {
        return 0.0;
    }
    (0.35 + 0.65 * (at.fract() * std::f64::consts::PI).sin()) as f32 / LEVEL_GAIN
}

/// 眨眼：回傳（眼皮 0 張開 → 1 閉上, 下一次要眨的時間）。rand 回 0–1，測試給固定值
pub fn blink_at(t: f64, next: f64, rand: impl FnOnce() -> f64) -> (f64, f64) {
    let b = t - next;
    if b < 0.0 {
        (0.0, next)
    } else if b < 0.15 {
        ((b / 0.15 * std::f64::consts::PI).sin(), next)
    } else {
        (0.0, t + 3.0 + rand() * 2.0)
    }
}

/// 頭與脊椎（弧度）
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub neck_x: f64,
    pub neck_y: f64,
    pub neck_z: f64,
    pub spine_x: f64,
    pub eye_yaw: f64,
}

/// 每一種狀態的身體語言
pub fn pose_at(state: AvatarState, t: f64) -> Pose {
    let breathe = (t * 1.6).sin() * 0.02;
    let sway = (t * 0.5).sin() * 0.06;
    match state {
        // 眼睛往旁、頭微歪
        AvatarState::Thinking => Pose {
            neck_x: -0.04,
            neck_y: 0.12,
            neck_z: 0.08,
            spine_x: breathe,
            eye_yaw: 0.35,
        },
        // 每 2.5 秒輕輕點一次頭
        AvatarState::Listening => {
            let k = (t % 2.5) / 2.5;
            let nod = if k < 0.2 {
                (k / 0.2 * std::f64::consts::PI).sin() * 0.12
            } else {
                0.0
            };
            Pose {
                neck_x: nod,
                neck_y: sway * 0.5,
                neck_z: 0.0,
                spine_x: breathe,
                eye_yaw: 0.0,
            }
        }
        AvatarState::Speaking => Pose {
            neck_x: (t * 3.1).sin() * 0.025,
            neck_y: sway,
            neck_z: (t * 1.3).sin() * 0.02,
            spine_x: breathe,
            eye_yaw: 0.0,
        },
        AvatarState::Idle => Pose {
            neck_x: 0.0,
            neck_y: sway,
            neck_z: 0.0,
            spine_x: breathe,
            eye_yaw: 0.0,
        },
    }
}

/// VRM 內建表情的權重（模型的 angry 不用）
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Faces {
    pub happy: f64,
    pub relaxed: f64,
    pub sad: f64,
    pub surprised: f64,
}

/// 心情 → 表情（介面 §① 的對照表）。沒在講話：嘴角帶一點笑
pub fn mood_faces(mood: Option<Mood>, state: AvatarState) -> Faces {
    let f = Faces::default();
    if matches!(state, AvatarState::Idle | AvatarState::Listening) {
        return Faces { relaxed: 0.25, ..f };
    }
    match mood {
        Some(Mood::Happy) => Faces { happy: 0.8, ..f },
        Some(Mood::Playful) => Faces {
            happy: 0.5,
            relaxed: 0.4,
            ..f
        },
        Some(Mood::Worried) => Faces { sad: 0.55, ..f },
        Some(Mood::Surprised) => Faces {
            surprised: 0.8,
            ..f
        },
        Some(Mood::Serious) | None => f,
    }
}

/// 表情不要一下跳過去：每幀往目標靠近（約 0.2 秒到位）
pub fn ease(cur: f64, target: f64, dt: f64) -> f64 {
    cur + (target - cur) * (dt * 10.0).min(1.0)
}

/// 右手和頭（弧度）：up 上臂放下多少、fore 往前帶、bend 手肘、turn 頸往內容轉
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arm {
    pub up: f64,
    pub fore: f64,
    pub turn: f64,
    pub bend: f64,
}

/// 上臂繞 Z 轉這麼多：T 字站姿的手放下來貼著身體（網頁 ARM_DOWN）
pub const ARM_DOWN: f64 = 1.35;

/// 指著畫面左邊的內容講：右手抬起、手肘彎、頭轉過去；照網頁 pointAt
pub fn point_at(on: bool) -> Arm {
    if on {
        Arm {
            up: 0.55,
            fore: -0.95,
            turn: -0.5,
            bend: -1.25,
        }
    } else {
        Arm {
            up: ARM_DOWN,
            fore: 0.0,
            turn: 0.0,
            bend: 0.0,
        }
    }
}

impl Arm {
    /// 往目標靠近一步（同 [`ease`]）
    pub fn toward(self, to: Arm, dt: f64) -> Arm {
        Arm {
            up: ease(self.up, to.up, dt),
            fore: ease(self.fore, to.fore, dt),
            turn: ease(self.turn, to.turn, dt),
            bend: ease(self.bend, to.bend, dt),
        }
    }
}

/// 旁邊的內容在哪一邊
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// 頸往內容那邊轉多少（弧度，負＝畫面左邊）。網頁 GLANCE＝−0.22
pub const GLANCE: f64 = 0.22;

/// 旁邊有內容時，她沒在講話（想、聽、閒著）就轉頭一起看；一開口轉回來看你（2026-10-26 站長：「人物要有沈浸感」）
pub fn glance(look_at: Option<Side>, state: AvatarState) -> f64 {
    match look_at {
        _ if state == AvatarState::Speaking => 0.0,
        Some(Side::Left) => -GLANCE,
        Some(Side::Right) => GLANCE,
        None => 0.0,
    }
}

/// 眼睛能轉多少（VRM 的 lookAt rangeMap）：看的角度（輸入上限, 眼球最多轉幾度）
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EyeRange {
    pub inner: (f64, f64),
    pub outer: (f64, f64),
    pub up: (f64, f64),
    pub down: (f64, f64),
}

/// 旁邊的內容在哪（以頭為中心，右、上、前；公尺）。網頁 toContent
const CONTENT: (f64, f64, f64) = (1.6, 0.25, 0.6);

/// 眼睛看哪裡（右、上、前）：照 [`glance`]，頭轉過去看內容時眼睛也看內容，其他時候看鏡頭
pub fn gaze(look_at: Option<Side>, state: AvatarState, camera: (f64, f64, f64)) -> (f64, f64, f64) {
    let g = glance(look_at, state);
    if g == 0.0 {
        return camera;
    }
    (CONTENT.0 * g.signum(), CONTENT.1, CONTENT.2)
}

/// 看的方向（度，yaw 正＝畫面右、up 正＝往上）→ 左右眼骨頭的轉角（弧度 x、y），照 three-vrm VRMLookAtBoneApplier
pub fn eye_turns(r: &EyeRange, yaw: f64, up: f64) -> [(f64, f64); 2] {
    let map = |(max, out): (f64, f64), v: f64| (out * (v / max).clamp(0.0, 1.0)).to_radians();
    let x = if up > 0.0 {
        -map(r.up, up)
    } else {
        map(r.down, -up)
    };
    // 她面向鏡頭：左眼在畫面右邊，往右看是往外
    if yaw > 0.0 {
        [(x, map(r.outer, yaw)), (x, map(r.inner, yaw))]
    } else {
        [(x, -map(r.inner, -yaw)), (x, -map(r.outer, -yaw))]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // mutation：沒聲音也張嘴 / 開多大不照音量 / 同一個字嘴型會變 → 紅
    #[test]
    fn mouth_follows_level_and_text() {
        let at =
            |i: f64, frac: f64, level: f32| mouth_at("好，我看", (i + frac) / CHARS_PER_S, level);
        assert_eq!(at(0.0, 0.5, 0.0), None);
        assert_eq!(at(0.0, 0.5, SILENCE / 2.0), None);
        assert_eq!(at(0.0, 0.2, 0.1).unwrap().0, at(0.0, 0.8, 0.1).unwrap().0);
        assert!(at(0.0, 0.5, 0.2).unwrap().1 > at(0.0, 0.5, 0.05).unwrap().1);
        assert_eq!(at(0.0, 0.5, 5.0).unwrap().1, 1.0);
        // 有聲音時標點不閉嘴：第 2 格輪到「我」（標點已跳過）
        let (s1, _) = at(1.0, 0.5, 0.1).unwrap();
        assert_eq!(s1, MOUTHS['我' as usize % 5]);
        assert!(mouth_at("", 1.0, 0.2).is_some());
        assert_eq!(mouth_at("好", -1.0, 0.2), None);
    }

    // mutation：標點還張嘴 / 張到超過 1 / 沒字會爆 → 紅
    #[test]
    fn silent_mouth_follows_words() {
        let open = |i: f64| {
            mouth_at(
                "好，我",
                i / CHARS_PER_S,
                silent_level("好，我", i / CHARS_PER_S),
            )
        };
        assert!((open(0.5).unwrap().1 - 1.0).abs() < 1e-3);
        assert!((0.3..0.5).contains(&open(0.02).unwrap().1));
        assert_eq!(open(1.5), None);
        assert_eq!(silent_level("", 1.0), 0.0);
    }

    // mutation：指完手沒放回去 → 紅
    #[test]
    fn arm_goes_up_and_back() {
        let mut a = point_at(false);
        for _ in 0..30 {
            a = a.toward(point_at(true), 1.0 / 30.0);
        }
        assert!((a.up - 0.55).abs() < 0.01 && (a.turn + 0.5).abs() < 0.01);
        for _ in 0..30 {
            a = a.toward(point_at(false), 1.0 / 30.0);
        }
        assert!((a.up - ARM_DOWN).abs() < 0.01 && a.bend.abs() < 0.01);
    }

    // mutation：眨完沒排下一次 / 間隔不在 3–5 秒 → 紅
    #[test]
    fn blink() {
        assert_eq!(blink_at(0.5, 1.0, || 0.5).0, 0.0);
        assert!((blink_at(1.075, 1.0, || 0.5).0 - 1.0).abs() < 0.05);
        assert_eq!(blink_at(1.2, 1.0, || 0.5), (0.0, 1.2 + 4.0));
    }

    // mutation：在想時眼睛沒往旁 / 在聽沒點頭 → 紅
    #[test]
    fn body_language() {
        assert!(pose_at(AvatarState::Thinking, 1.0).eye_yaw > 0.0);
        assert!(pose_at(AvatarState::Listening, 0.25).neck_x > 0.05);
        assert_eq!(pose_at(AvatarState::Idle, 0.25).neck_x, 0.0);
    }

    // mutation：心情沒對到表情 / 沒在講還掛著擔心的臉 / 表情一下跳過去 → 紅
    #[test]
    fn mood_to_faces() {
        let speaking = |m| mood_faces(Some(m), AvatarState::Speaking);
        assert_eq!(
            speaking(Mood::Happy),
            Faces {
                happy: 0.8,
                ..Faces::default()
            }
        );
        assert_eq!(
            speaking(Mood::Playful),
            Faces {
                happy: 0.5,
                relaxed: 0.4,
                ..Faces::default()
            }
        );
        assert!(speaking(Mood::Worried).sad > 0.4);
        assert!(mood_faces(Some(Mood::Surprised), AvatarState::Thinking).surprised > 0.4);
        assert_eq!(speaking(Mood::Serious), Faces::default());
        assert_eq!(
            mood_faces(Some(Mood::Worried), AvatarState::Idle),
            Faces {
                relaxed: 0.25,
                ..Faces::default()
            }
        );
        let one = ease(0.0, 1.0, 1.0 / 60.0);
        assert!(one > 0.0 && one < 0.5);
    }

    // 後端 stage_mood.MOODS 的五個字都認得；多加了要改這裡和對照表
    #[test]
    fn parses_backend_moods() {
        for s in ["happy", "playful", "serious", "worried", "surprised"] {
            assert!(Mood::parse(s).is_some(), "{s}");
        }
        assert_eq!(Mood::parse("angry"), None);
    }

    // mutation：講話時也看內容 / 沒內容也轉 / 方向反了 → 紅
    // mutation：內外側對調 / 上下反過來 / 超過上限還一直轉 → 紅
    #[test]
    fn eyes_turn_within_range() {
        let r = EyeRange {
            inner: (90.0, 8.0),
            outer: (90.0, 12.0),
            up: (90.0, 10.0),
            down: (90.0, 10.0),
        };
        let deg = |yaw, up| eye_turns(&r, yaw, up).map(|(x, y)| (x.to_degrees(), y.to_degrees()));
        let near = |a: [(f64, f64); 2], b: [(f64, f64); 2]| {
            (a.iter().zip(&b)).all(|(a, b)| (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9)
        };
        assert!(near(deg(45.0, 0.0), [(0.0, 6.0), (0.0, 4.0)]));
        assert!(near(deg(-45.0, 45.0), [(-5.0, -4.0), (-5.0, -6.0)]));
        assert!(near(deg(180.0, -90.0), [(10.0, 12.0), (10.0, 8.0)]));
    }

    // mutation：講話時還看內容 / 左右反過來 → 紅
    #[test]
    fn eyes_follow_the_glance() {
        let cam = (0.0, -0.25, 2.0);
        let at = |side, state| gaze(side, state, cam);
        assert!(at(Some(Side::Left), AvatarState::Idle).0 < 0.0);
        assert!(at(Some(Side::Right), AvatarState::Thinking).0 > 0.0);
        assert_eq!(at(Some(Side::Left), AvatarState::Speaking), cam);
        assert_eq!(at(None, AvatarState::Idle), cam);
    }

    #[test]
    fn reads_along() {
        for s in [
            AvatarState::Idle,
            AvatarState::Listening,
            AvatarState::Thinking,
        ] {
            assert!(glance(Some(Side::Left), s) < 0.0);
            assert!(glance(Some(Side::Right), s) > 0.0);
        }
        assert_eq!(glance(Some(Side::Left), AvatarState::Speaking), 0.0);
        assert_eq!(glance(None, AvatarState::Idle), 0.0);
    }
}
