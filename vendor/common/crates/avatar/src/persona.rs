//! 每位人物的個性：同一套動作規則，幅度、臉的濃淡和習慣動作不同。一人一列，不另寫程式。
use crate::motion::Gesture;

/// 習慣動作：每隔幾句開頭做一次
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Habit {
    None,
    /// 歪一下頭
    Tilt,
    /// 抬一下下巴
    ChinUp,
    /// 連點兩下頭
    DoubleNod,
    /// 眨一眼
    Wink,
    /// 眼睛往上想一下
    EyesUp,
    /// 往前湊
    LeanIn,
    /// 眼睛往旁邊瞄一下
    Glance,
    /// 低頭沉一下
    Dip,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Persona {
    /// 頭和身體動作的幅度
    pub amp: f64,
    /// 臉的濃淡
    pub face: f64,
    pub habit: Habit,
    /// 變化從第幾個開始，兩位人物同一句話不會一模一樣
    pub start: u8,
}

/// 沒設定的人物：原本的幅度、沒有習慣動作
impl Default for Persona {
    fn default() -> Self {
        Persona {
            amp: 1.0,
            face: 1.0,
            habit: Habit::None,
            start: 0,
        }
    }
}

/// 習慣動作多長（秒）
pub const HABIT_S: f64 = 1.1;

/// id → 個性；不認得的照預設
pub fn persona(id: &str) -> Persona {
    use Habit::*;
    let (amp, face, habit, start) = match id {
        "manager.chief" => (1.0, 1.0, Tilt, 0),
        "tutor.math" => (0.8, 0.9, EyesUp, 1),
        "tutor.hw" => (0.85, 0.9, Dip, 2),
        "tutor.ai" => (0.9, 1.0, Glance, 1),
        "tutor.cook" => (1.25, 1.15, ChinUp, 0),
        "tutor.kitchen" => (1.2, 1.1, DoubleNod, 1),
        "tutor.health" => (1.15, 1.05, DoubleNod, 2),
        "tutor.game" => (1.2, 1.15, Wink, 2),
        "tutor.music" => (1.25, 1.1, Tilt, 1),
        "tutor.listen" => (1.1, 1.1, LeanIn, 2),
        "tutor.ko" => (1.15, 1.15, Wink, 0),
        "tutor.lingo" => (0.8, 0.95, Dip, 1),
        "tutor.psych" => (0.75, 1.0, Tilt, 2),
        "tutor.learn" => (1.05, 1.0, LeanIn, 0),
        "tutor.biz" => (1.0, 0.95, ChinUp, 2),
        "tutor.invest" => (0.85, 0.9, Glance, 0),
        "tutor.trade" => (0.9, 0.95, LeanIn, 1),
        _ => return Persona::default(),
    };
    Persona {
        amp,
        face,
        habit,
        start,
    }
}

/// 習慣動作開始 `since` 秒時加上去的姿勢；回傳的第二個值＝右眼要闔多少（眨一眼用）
pub fn habit(h: Habit, since: f64) -> (Gesture, f64) {
    let mut g = Gesture::default();
    if !(0.0..HABIT_S).contains(&since) {
        return (g, 0.0);
    }
    // 去了又回來
    let a = (since / HABIT_S * std::f64::consts::PI).sin();
    let mut wink = 0.0;
    match h {
        Habit::None => {}
        Habit::Tilt => g.neck_z = 0.2 * a,
        Habit::ChinUp => g.neck_x = -0.16 * a,
        Habit::DoubleNod => {
            g.neck_x = (since / HABIT_S * 2.0 * std::f64::consts::PI).sin().abs() * 0.16
        }
        Habit::Wink => {
            wink = a;
            g.neck_z = 0.08 * a;
        }
        Habit::EyesUp => {
            g.eye_up = 0.7 * a;
            g.eye_yaw = 0.5 * a;
        }
        Habit::LeanIn => g.spine_x = 0.12 * a,
        Habit::Glance => g.eye_yaw = -0.9 * a,
        Habit::Dip => {
            g.neck_x = 0.14 * a;
            g.spine_x = 0.04 * a;
        }
    }
    (g, wink)
}

#[cfg(test)]
mod tests {
    use super::*;

    // mutation：兩位老師一模一樣、習慣動作做完沒收回來 → 紅
    #[test]
    fn people_differ_and_habits_return() {
        assert_ne!(persona("tutor.math"), persona("tutor.cook"));
        assert_eq!(persona("別人"), Persona::default());
        for h in [
            Habit::Tilt,
            Habit::ChinUp,
            Habit::DoubleNod,
            Habit::Wink,
            Habit::EyesUp,
            Habit::LeanIn,
            Habit::Glance,
            Habit::Dip,
        ] {
            assert_ne!(habit(h, HABIT_S / 4.0), (Gesture::default(), 0.0), "{h:?}");
            assert_eq!(habit(h, HABIT_S), (Gesture::default(), 0.0), "{h:?}");
        }
    }
}
