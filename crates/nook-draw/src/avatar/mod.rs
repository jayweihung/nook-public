//! Natasha 人物（介面 §①）：App 每幀給 `AvatarInput`，`Avatar::update` 算出這一幀的骨頭和表情（`Frame`），
//! `render::Offscreen` 畫出來。模型檔由 App 下載和快取，這裡不連網路。
use std::collections::HashMap;

use glam::{EulerRot, Mat4, Quat, Vec3};

pub mod model;
pub mod motion;
pub mod pose;
pub mod render;
pub mod spring;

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

pub struct Avatar {
    pub model: model::Model,
    rest: pose::Rest,
    head_y: f32,
    t: f64,
    blink_next: f64,
    faces: motion::Faces,
    glance: f64,
    arm: motion::Arm,
    /// 眼睛現在看的方向（度：往畫面右、往上）
    eyes: (f64, f64),
    words: String,
    since: f64,
    seed: u64,
    springs: spring::State,
}

fn euler(x: f64, y: f64, z: f64) -> Quat {
    // three.js 的 rotation.set(x, y, z) 預設 XYZ 順序
    Quat::from_euler(EulerRot::XYZ, x as f32, y as f32, z as f32)
}

impl Avatar {
    pub fn load(bytes: &[u8]) -> Result<Avatar, LoadError> {
        let model = model::Model::load(bytes)?;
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
            glance: 0.0,
            arm: motion::point_at(false),
            eyes: (0.0, 0.0),
            words: String::new(),
            since: 0.0,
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

    /// 往前走 dt 秒，算這一幀
    pub fn update(&mut self, input: &AvatarInput, dt: f64) -> Frame {
        self.t += dt;
        let t = self.t;
        if input.words != self.words {
            self.words.clone_from(&input.words);
            self.since = t;
        }
        let p = motion::pose_at(input.state, t);
        self.arm = self.arm.toward(motion::point_at(input.pointing), dt);
        let arm = self.arm;
        // 指著的時候頭由 arm.turn 轉過去
        let turn = if input.pointing {
            0.0
        } else {
            motion::glance(input.look_at, input.state)
        };
        self.glance = motion::ease(self.glance, turn, dt);
        let neck = euler(p.neck_x, p.neck_y + arm.turn + self.glance, p.neck_z);
        let spine = euler(p.spine_x, 0.0, 0.0);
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
            let yaw = f64::from(d.x.atan2(d.z)) + p.eye_yaw;
            let up = f64::from(d.y.atan2(d.x.hypot(d.z)));
            self.eyes.0 = motion::ease(self.eyes.0, yaw.to_degrees(), dt);
            self.eyes.1 = motion::ease(self.eyes.1, up.to_degrees(), dt);
            let [l, rt] = motion::eye_turns(r, self.eyes.0, self.eyes.1);
            turns.insert("leftEye", euler(l.0, l.1, 0.0));
            turns.insert("rightEye", euler(rt.0, rt.1, 0.0));
        }
        // 卡頓時一幀 dt 很大，彈簧會爆開：最多照 1/20 秒算
        let world =
            self.rest
                .world_springs(&self.model, &turns, &mut self.springs, dt.min(0.05) as f32);

        let r = self.rand();
        let (lid, next) = motion::blink_at(t, self.blink_next, || r);
        self.blink_next = next;
        let want = motion::mood_faces(input.mood, input.state);
        let f = &mut self.faces;
        f.happy = motion::ease(f.happy, want.happy, dt);
        f.relaxed = motion::ease(f.relaxed, want.relaxed, dt);
        f.sad = motion::ease(f.sad, want.sad, dt);
        f.surprised = motion::ease(f.surprised, want.surprised, dt);
        let mut faces = vec![
            ("blink", lid as f32),
            ("happy", f.happy as f32),
            ("relaxed", f.relaxed as f32),
            ("sad", f.sad as f32),
            ("surprised", f.surprised as f32),
        ];
        let mouth = (input.state == AvatarState::Speaking)
            .then(|| motion::mouth_at(&input.words, t - self.since, input.level))
            .flatten();
        if let Some((shape, open)) = mouth {
            faces.push((shape.preset(), open * 0.8));
        }

        Frame {
            joints: pose::joint_matrices(&self.model, &world),
            morph: pose::morph_weights(&self.model, &faces),
            head_y: self.head_y,
        }
    }
}
