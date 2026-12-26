//! Natasha 人物（介面 §①）：App 每幀給 `AvatarInput`，`Avatar::update` 算出這一幀的骨頭和表情（`Frame`），
//! `render::Offscreen` 畫出來。模型檔由 App 下載和快取，這裡不連網路。
use std::collections::HashMap;

use glam::{EulerRot, Mat4, Quat, Vec3};

pub mod file;
pub mod model;
pub mod motion;
pub mod pose;
pub mod prop;
pub mod render;
pub mod spring;
pub mod stage;
pub mod wave;

pub use model::LoadError;
pub use motion::{AvatarState, Mood, Side};

/// App 每幀給的（介面 §①）
#[derive(Clone, Debug)]
pub struct AvatarInput {
    pub state: AvatarState,
    pub mood: Option<Mood>,
    /// 0–1，播放中的音量（RMS）；不在講話時 0
    pub level: f32,
    /// 正在念的那一句
    pub words: String,
    pub look_at: Option<Side>,
    /// 右手指著畫面左邊的內容（老師寫板書時）
    pub pointing: bool,
}

/// 這一幀要畫的：每個 skin 的蒙皮矩陣、每個 mesh 的 morph 權重、鏡頭對準的頭高
pub struct Frame {
    pub joints: Vec<Vec<Mat4>>,
    pub morph: Vec<Vec<f32>>,
    pub head_y: f32,
}

/// 一小步最長幾秒
const STEP: f64 = 1.0 / 60.0;
/// 合嘴的速度（[`motion::ease`] 的 dt 倍數；0.8 ≈ 0.12 秒收掉六成）
const MOUTH_RELEASE: f64 = 0.8;
/// 一幀最多補走幾秒（4 fps 以上都跟得上）
const MAX_WALK: f64 = 0.25;

pub struct Avatar {
    pub model: model::Model,
    rest: pose::Rest,
    head_y: f32,
    t: f64,
    blink_next: f64,
    faces: motion::Faces,
    /// 現在的語氣和它開始的時間（換語氣或換句子重算）
    mood: Option<Mood>,
    mood_since: f64,
    /// 臉往頭和眼睛的動作靠近中的值，換語氣不跳
    gesture: motion::Gesture,
    /// 聽到的音量（緩衝過），人往前靠、抬眉用
    hear: f64,
    glance: f64,
    arm: motion::Arm,
    /// 眼睛現在看的方向（度：往畫面右、往上）
    eyes: (f64, f64),
    words: String,
    since: f64,
    seed: u64,
    springs: spring::State,
    state: Option<AvatarState>,
    /// 換狀態時新舊姿勢的差，慢慢收掉（直接換頭會一下子轉過去）
    carry: motion::Pose,
    /// 嘴現在的形和張多大
    mouth: (motion::Mouth, f64),
}

fn euler(x: f64, y: f64, z: f64) -> Quat {
    // three.js 的 rotation.set(x, y, z) 預設 XYZ 順序
    Quat::from_euler(EulerRot::XYZ, x as f32, y as f32, z as f32)
}

impl Avatar {
    pub fn load(bytes: &[u8]) -> Result<Avatar, LoadError> {
        Avatar::new(model::Model::load(bytes)?)
    }

    fn new(model: model::Model) -> Result<Avatar, LoadError> {
        let rest = pose::Rest::new(&model);
        let head = *model
            .humanoid
            .get("head")
            .ok_or(LoadError::Missing("head 骨頭"))?;
        let head_y = rest.world(&model, &HashMap::new())[head].w_axis.y;
        Ok(Avatar {
            rest,
            head_y,
            t: 0.0,
            blink_next: 1.0,
            faces: Default::default(),
            mood: None,
            mood_since: 0.0,
            gesture: Default::default(),
            hear: 0.0,
            glance: 0.0,
            arm: motion::point_at(false),
            eyes: (0.0, 0.0),
            words: String::new(),
            since: 0.0,
            state: None,
            carry: Default::default(),
            mouth: (motion::Mouth::Aa, 0.0),
            seed: 0x9E37_79B9_7F4A_7C15,
            springs: spring::State::new(&model.springs, model.nodes.len()),
            model,
        })
    }

    fn rand(&mut self) -> f64 {
        // xorshift64：眨眼間隔用，不用真隨機
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        (self.seed >> 11) as f64 / (1u64 << 53) as f64
    }

    /// 往前走 dt 秒，算這一幀。幀率低時拆成小步走：頭和彈簧要一起動，
    /// 頭一步轉到底、彈簧只跟一點點，頭髮會炸成尖刺
    pub fn update(&mut self, input: &AvatarInput, dt: f64) -> Frame {
        // 停太久（切到背景）不用全部補走
        let walk = dt.min(MAX_WALK);
        self.t += dt - walk;
        // 超過一點點仍走一步：60 fps 的幀時間在 16.7 毫秒上下跳，一下一步一下兩步頭髮會抖
        let n = (walk / STEP - 0.25).ceil().max(1.0);
        for _ in 1..n as u32 {
            self.step(input, walk / n);
        }
        let (world, faces) = self.step(input, walk / n);
        Frame {
            joints: pose::joint_matrices(&self.model, &world),
            morph: pose::morph_weights(&self.model, &faces),
            head_y: self.head_y,
        }
    }

    /// 走一小步，回傳這一步的骨頭和表情
    fn step(&mut self, input: &AvatarInput, dt: f64) -> (Vec<Mat4>, Vec<(&'static str, f32)>) {
        self.t += dt;
        let t = self.t;
        if input.words != self.words || input.mood != self.mood {
            self.mood = input.mood;
            self.mood_since = t;
        }
        if input.words != self.words {
            self.words.clone_from(&input.words);
            self.since = t;
        }
        let want = motion::gesture(input.mood, input.state, t - self.mood_since);
        let g = &mut self.gesture;
        // 點頭本身就是一條曲線，不再追一次（追了會變淺）
        g.neck_x = motion::ease(g.neck_x, want.neck_x, dt * 2.0);
        g.neck_y = motion::ease(g.neck_y, want.neck_y, dt);
        g.neck_z = motion::ease(g.neck_z, want.neck_z, dt);
        g.spine_x = motion::ease(g.spine_x, want.spine_x, dt);
        g.eye_yaw = motion::ease(g.eye_yaw, want.eye_yaw, dt);
        g.eye_up = motion::ease(g.eye_up, want.eye_up, dt);
        let g = *g;
        let mut p = motion::pose_at(input.state, t);
        // 只緩衝換狀態的落差：整條姿勢拿去追的話點頭會變淺
        let c = &mut self.carry;
        if let Some(old) = self
            .state
            .replace(input.state)
            .filter(|s| *s != input.state)
        {
            let q = motion::pose_at(old, t);
            c.neck_x += q.neck_x - p.neck_x;
            c.neck_y += q.neck_y - p.neck_y;
            c.neck_z += q.neck_z - p.neck_z;
            c.spine_x += q.spine_x - p.spine_x;
            c.eye_yaw += q.eye_yaw - p.eye_yaw;
        }
        for (c, v) in [
            (&mut c.neck_x, &mut p.neck_x),
            (&mut c.neck_y, &mut p.neck_y),
            (&mut c.neck_z, &mut p.neck_z),
            (&mut c.spine_x, &mut p.spine_x),
            (&mut c.eye_yaw, &mut p.eye_yaw),
        ] {
            *v += *c;
            *c = motion::ease(*c, 0.0, dt * 0.5);
        }
        self.arm = self.arm.toward(motion::point_at(input.pointing), dt);
        let arm = self.arm;
        // 指著的時候頭由 arm.turn 轉過去
        let turn = if input.pointing {
            0.0
        } else {
            motion::glance(input.look_at, input.state)
        };
        self.glance = motion::ease(self.glance, turn, dt);
        let neck = euler(
            p.neck_x + g.neck_x,
            p.neck_y + g.neck_y + arm.turn + self.glance,
            p.neck_z + g.neck_z,
        );
        let heard = if input.state == AvatarState::Listening {
            f64::from(motion::loudness(input.level))
        } else {
            0.0
        };
        self.hear = motion::ease(self.hear, heard, dt * 0.5);
        let spine = euler(
            p.spine_x + g.spine_x + self.hear * motion::HEAR_LEAN,
            0.0,
            0.0,
        );
        let mut turns: HashMap<&str, Quat> = [
            ("neck", neck),
            ("spine", spine),
            (
                "leftUpperArm",
                Quat::from_rotation_z(-motion::ARM_DOWN as f32),
            ),
            ("rightUpperArm", euler(0.0, arm.fore, arm.up)),
            ("rightLowerArm", euler(0.0, arm.fore * 0.6, arm.bend)),
        ]
        .into();
        if let Some(r) = &self.model.eyes {
            // 眼睛從頭看出去的方向：頭在晃，眼睛還是對著同一個地方
            let cam = (
                0.0,
                -f64::from(render::CAM_DROP),
                f64::from(render::CAM_BACK),
            );
            let (x, y, z) = if input.pointing {
                motion::gaze(Some(Side::Left), AvatarState::Idle, cam)
            } else {
                motion::gaze(input.look_at, input.state, cam)
            };
            let d = (spine * neck).inverse() * Vec3::new(x as f32, y as f32, z as f32);
            let yaw = f64::from(d.x.atan2(d.z)) + p.eye_yaw + g.eye_yaw;
            let up = f64::from(d.y.atan2(d.x.hypot(d.z))) + g.eye_up;
            self.eyes.0 = motion::ease(self.eyes.0, yaw.to_degrees(), dt);
            self.eyes.1 = motion::ease(self.eyes.1, up.to_degrees(), dt);
            let [l, rt] = motion::eye_turns(r, self.eyes.0, self.eyes.1);
            turns.insert("leftEye", euler(l.0, l.1, 0.0));
            turns.insert("rightEye", euler(rt.0, rt.1, 0.0));
        }
        let world = self
            .rest
            .world_springs(&self.model, &turns, &mut self.springs, dt as f32);

        let r = self.rand();
        let (lid, next) = motion::blink_at(t, self.blink_next, || r);
        self.blink_next = next;
        let mouth = (input.state == AvatarState::Speaking)
            .then(|| motion::mouth_at(&input.words, t - self.since, input.level))
            .flatten();
        // 張嘴馬上跟、合嘴慢一點：聲音一段一段到，段和段的小空隙不要啪地閉上
        let target = mouth.map_or(0.0, |(shape, open)| {
            self.mouth.0 = shape;
            f64::from(open)
        });
        self.mouth.1 = if target >= self.mouth.1 {
            target
        } else {
            motion::ease(self.mouth.1, target, dt * MOUTH_RELEASE)
        };
        let open = self.mouth.1;
        let mut want = motion::mood_faces(input.mood, input.state, t - self.mood_since);
        if let Some(i) = motion::PARTS.iter().position(|p| *p == "Fcl_BRW_Surprised") {
            want[i] += self.hear * motion::HEAR_BROW;
        }
        for (f, w) in self.faces.iter_mut().zip(want) {
            *f = motion::ease(*f, w, dt);
        }
        let mut faces = vec![("blink", motion::lid_weight(lid, &self.faces) as f32)];
        for (i, name) in motion::PARTS.iter().enumerate() {
            faces.push((name, motion::part_weight(name, self.faces[i], open) as f32));
        }
        if open > 0.01 {
            faces.push((self.mouth.0.preset(), open as f32 * 0.8));
        }
        (world, faces)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use model::tests::tiny;

    /// 頭、脖子、上半身的最小模型；蒙皮骨頭依序是原本那根、脖子、上半身
    fn avatar() -> Avatar {
        let mut m = tiny();
        m.nodes.push(m.nodes[0].clone());
        m.humanoid.insert("neck".into(), 1);
        m.skins[0].joints.push(1);
        m.skins[0].inverse_bind.push(Mat4::IDENTITY);
        m.nodes.push(m.nodes[0].clone());
        m.humanoid.insert("spine".into(), 2);
        m.skins[0].joints.push(2);
        m.skins[0].inverse_bind.push(Mat4::IDENTITY);
        Avatar::new(m).unwrap()
    }

    fn say(a: &mut Avatar, mood: Option<Mood>, words: &str, frames: usize) -> Quat {
        let input = AvatarInput {
            state: AvatarState::Speaking,
            mood,
            level: 0.0,
            words: words.into(),
            look_at: None,
            pointing: false,
        };
        let mut neck = Quat::IDENTITY;
        for _ in 0..frames {
            neck = Quat::from_mat4(&a.update(&input, 1.0 / 30.0).joints[0][1]);
        }
        neck
    }

    // mutation：換狀態直接用新姿勢（頭一格就轉過去） → 紅
    #[test]
    fn state_change_does_not_jump() {
        let mut a = avatar();
        let mut input = AvatarInput {
            state: AvatarState::Idle,
            mood: None,
            level: 0.0,
            words: String::new(),
            look_at: None,
            pointing: false,
        };
        let mut last = None;
        let mut most = 0.0f32;
        for state in [
            AvatarState::Idle,
            AvatarState::Thinking,
            AvatarState::Speaking,
            AvatarState::Idle,
        ] {
            input.state = state;
            for _ in 0..90 {
                let neck = Quat::from_mat4(&a.update(&input, 1.0 / 30.0).joints[0][1]);
                if let Some(q) = last.replace(neck) {
                    most = most.max(neck.angle_between(q).to_degrees());
                }
            }
        }
        assert!(most < 3.0, "{most}");
    }

    // mutation：聲音一停嘴就直接歸零（段和段之間亂閉），或一直不合 → 紅
    #[test]
    fn mouth_closes_smoothly_between_chunks() {
        let mut a = avatar();
        let mut input = AvatarInput {
            state: AvatarState::Speaking,
            mood: None,
            level: 0.3,
            words: "好".into(),
            look_at: None,
            pointing: false,
        };
        a.update(&input, 1.0 / 30.0);
        let loud = a.mouth.1;
        input.level = 0.0;
        a.update(&input, 1.0 / 30.0);
        assert!(a.mouth.1 > loud * 0.5 && a.mouth.1 < loud, "{}", a.mouth.1);
        for _ in 0..30 {
            a.update(&input, 1.0 / 30.0);
        }
        assert!(a.mouth.1 < 0.01);
    }

    // mutation：在想的時候沒表情，或眼神定住不動 → 紅
    #[test]
    fn thinking_shows_on_the_face_and_moves() {
        let t = AvatarState::Thinking;
        assert_ne!(motion::mood_faces(None, t, 0.0), motion::Faces::default());
        let (a, b) = (motion::pose_at(t, 1.4), motion::pose_at(t, 4.3));
        assert!(a.neck_z > 0.1 && b.neck_z < -0.1);
    }

    // mutation：換語氣或換句子不重算開始時間（驚訝一直是淡的、點頭不再點） → 紅
    #[test]
    fn mood_clock_restarts() {
        let at = |n: &str| motion::PARTS.iter().position(|p| *p == n).unwrap();
        let eye = at("Fcl_EYE_Surprised");
        let mut a = avatar();
        say(&mut a, Some(Mood::Surprised), "一", 60);
        let faded = a.faces[eye];
        say(&mut a, Some(Mood::Surprised), "二", 15);
        assert!(a.faces[eye] > faded + 0.25);
        // 同一句、只換語氣
        say(&mut a, Some(Mood::Happy), "二", 60);
        say(&mut a, Some(Mood::Surprised), "二", 15);
        assert!(a.faces[eye] > faded + 0.25);
    }

    // mutation：身體前傾、後縮沒接到上半身骨頭，或正負反了 → 紅
    #[test]
    fn lean_reaches_the_spine() {
        let lean = |mood| {
            let turn = |mood| {
                let mut a = avatar();
                say(&mut a, mood, "一", 30);
                let input = AvatarInput {
                    state: AvatarState::Speaking,
                    mood,
                    level: 0.0,
                    words: "一".into(),
                    look_at: None,
                    pointing: false,
                };
                Quat::from_mat4(&a.update(&input, 1.0 / 30.0).joints[0][2])
            };
            (turn(None).inverse() * turn(mood))
                .to_euler(EulerRot::XYZ)
                .0
        };
        assert!(lean(Some(Mood::Emphasis)) > 0.1);
        assert!(lean(Some(Mood::Surprised)) < -0.02);
    }

    // mutation：超過 1/60 一點點就切兩步 → 紅
    #[test]
    fn jittery_60fps_takes_one_step() {
        let mut a = avatar();
        let input = AvatarInput {
            state: AvatarState::Speaking,
            mood: Some(Mood::Gentle),
            level: 0.0,
            words: "一".into(),
            look_at: None,
            pointing: false,
        };
        a.update(&input, 0.018);
        // 一步：追的比例是 0.018 × 10
        let want = motion::gesture(input.mood, input.state, 0.0).neck_z * 0.18;
        assert!((a.gesture.neck_z - want).abs() < 1e-9);
    }

    // mutation：一幀不拆小步（頭一步轉到底，彈簧跟不上、頭髮炸開） → 紅
    #[test]
    fn slow_frames_walk_in_small_steps() {
        let (mut a, mut b) = (avatar(), avatar());
        let input = AvatarInput {
            state: AvatarState::Speaking,
            mood: Some(Mood::Gentle),
            level: 0.0,
            words: "一".into(),
            look_at: None,
            pointing: false,
        };
        a.update(&input, 0.1);
        for _ in 0..6 {
            b.update(&input, 0.1 / 6.0);
        }
        assert!((a.gesture.neck_z - b.gesture.neck_z).abs() < 1e-9);
        assert!((a.t - b.t).abs() < 1e-9);
        // 停很久只補走最後一段，時間照算
        a.update(&input, 10.0);
        assert!((a.t - 10.1).abs() < 1e-9);
    }

    // mutation：語氣的歪頭、低頭、轉頭沒加到脖子上，或正負反了 → 紅
    #[test]
    fn gestures_reach_the_neck() {
        let turn = |mood| {
            let (mut a, mut b) = (avatar(), avatar());
            let base = say(&mut a, None, "一", 30);
            let with = say(&mut b, Some(mood), "一", 30);
            (base.inverse() * with).to_euler(EulerRot::XYZ)
        };
        assert!(turn(Mood::Curious).2 < -0.1);
        assert!(turn(Mood::Playful).2 > 0.1);
        assert!(turn(Mood::Playful).1 < -0.1);
        assert!(turn(Mood::Worried).0 > 0.08);
        assert!(turn(Mood::Thinking).1 > 0.15);
    }
}
