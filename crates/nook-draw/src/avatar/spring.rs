//! 彈簧骨（頭髮、裙子、袖子會晃）：照 VRMC_springBone 1.0 和 three-vrm 的 VRMSpringBoneJoint.update 搬。
//! shortcut: 只做球形碰撞（Natasha 只有球），不管 spring 的 center（她的 center 是 root、不會移動）；
//! 要讓模型走路、移動或換有膠囊的模型時，補膠囊和 center 空間。
use glam::{Mat4, Quat, Vec3};
use serde_json::Value;

/// 一根會晃的骨頭（spring 裡最後一個只當尾巴，不在這裡）
pub struct Joint {
    pub node: usize,
    /// 下一節在這根骨頭裡的位置（骨頭的方向和長度）
    child_t: Vec3,
    hit_radius: f32,
    stiffness: f32,
    /// gravityDir × gravityPower
    gravity: Vec3,
    drag: f32,
    colliders: Vec<usize>,
}

pub struct Collider {
    pub node: usize,
    offset: Vec3,
    radius: f32,
}

#[derive(Default)]
pub struct Setup {
    pub joints: Vec<Joint>,
    pub colliders: Vec<Collider>,
}

fn f(v: &Value, k: &str, d: f32) -> f32 {
    v.get(k).and_then(Value::as_f64).map_or(d, |x| x as f32)
}

fn v3(v: Option<&Value>, d: Vec3) -> Vec3 {
    let a: Option<Vec<f32>> = v
        .and_then(Value::as_array)
        .and_then(|a| a.iter().map(|x| x.as_f64().map(|x| x as f32)).collect());
    match a.as_deref() {
        Some(&[x, y, z]) => Vec3::new(x, y, z),
        _ => d,
    }
}

/// 讀 glTF JSON 裡的 VRMC_springBone；沒有就是空的（不會晃，照畫）。child_t 用節點的靜止位移
pub fn parse(json: &Value, child_t: impl Fn(usize) -> Option<Vec3>) -> Setup {
    let Some(sb) = json.pointer("/extensions/VRMC_springBone") else {
        return Setup::default();
    };
    let arr = |k: &str| {
        sb.get(k)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let colliders = arr("colliders")
        .iter()
        .filter_map(|c| {
            let s = c.pointer("/shape/sphere")?;
            Some(Collider {
                node: c.get("node")?.as_u64()? as usize,
                offset: v3(s.get("offset"), Vec3::ZERO),
                radius: f(s, "radius", 0.0),
            })
        })
        .collect();
    let groups: Vec<Vec<usize>> = arr("colliderGroups")
        .iter()
        .map(|g| {
            g.get("colliders")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_u64().map(|x| x as usize))
                        .collect()
                })
                .unwrap_or_default()
        })
        .collect();
    let mut joints = vec![];
    for s in arr("springs") {
        let cs: Vec<usize> = s
            .get("colliderGroups")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|g| groups.get(g.as_u64()? as usize))
            .flatten()
            .copied()
            .collect();
        let js = s
            .get("joints")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for w in js.windows(2) {
            let (Some(node), Some(child)) = (
                w[0].get("node").and_then(Value::as_u64),
                w[1].get("node").and_then(Value::as_u64),
            ) else {
                continue;
            };
            // 下一節的位移是 0 的話骨頭沒有方向，算不了，就不晃
            let Some(ct) = child_t(child as usize).filter(|t| t.length() > 1e-6) else {
                continue;
            };
            let j = &w[0];
            joints.push(Joint {
                node: node as usize,
                child_t: ct,
                hit_radius: f(j, "hitRadius", 0.0),
                stiffness: f(j, "stiffness", 1.0),
                gravity: v3(j.get("gravityDir"), Vec3::NEG_Y) * f(j, "gravityPower", 0.0),
                drag: f(j, "dragForce", 0.5),
                colliders: cs.clone(),
            });
        }
    }
    Setup { joints, colliders }
}

/// 每幀帶著走的：每根骨頭尾巴上一幀和這一幀的位置、現在的轉角
pub struct State {
    /// 節點 → 第幾根彈簧骨
    pub by_node: Vec<Option<usize>>,
    tails: Vec<(Vec3, Vec3)>,
    pub rot: Vec<Option<Quat>>,
    ready: bool,
}

impl State {
    pub fn new(s: &Setup, n_nodes: usize) -> State {
        let mut by_node = vec![None; n_nodes];
        for (k, j) in s.joints.iter().enumerate() {
            if let Some(b) = by_node.get_mut(j.node) {
                *b = Some(k);
            }
        }
        State {
            by_node,
            tails: vec![(Vec3::ZERO, Vec3::ZERO); s.joints.len()],
            rot: vec![None; s.joints.len()],
            ready: false,
        }
    }

    /// 第一次（或 reset 後）從這一幀的姿勢開始，不會一開始就甩一下
    pub fn start(&mut self, s: &Setup, world: &[Mat4]) {
        if self.ready {
            return;
        }
        for (k, j) in s.joints.iter().enumerate() {
            let tail = world[j.node].transform_point3(j.child_t);
            self.tails[k] = (tail, tail);
        }
        self.ready = true;
    }

    /// 算第 k 根骨頭這一幀的區域轉角。parent：父節點這一幀的世界矩陣；colliders：碰撞球所在節點的世界矩陣
    pub fn step(
        &mut self,
        s: &Setup,
        k: usize,
        rest: (Vec3, Quat, Vec3),
        parent: Mat4,
        colliders: &[Mat4],
        dt: f32,
    ) -> Quat {
        let j = &s.joints[k];
        let (t, r, sc) = rest;
        let init = parent * Mat4::from_scale_rotation_translation(sc, r, t);
        let pos = init.w_axis.truncate();
        let bone = init.transform_vector3(j.child_t);
        let len = bone.length();
        let axis = bone / len;
        let (prev, cur) = self.tails[k];
        let mut next =
            cur + (cur - prev) * (1.0 - j.drag) + axis * j.stiffness * dt + j.gravity * dt;
        let keep_len = |p: Vec3| pos + (p - pos).try_normalize().unwrap_or(axis) * len;
        next = keep_len(next);
        for &c in &j.colliders {
            let Some(c) = s.colliders.get(c) else {
                continue;
            };
            let center = colliders[c.node].transform_point3(c.offset);
            let d = next - center;
            let r = c.radius + j.hit_radius;
            if d.length() < r {
                next = keep_len(center + d.try_normalize().unwrap_or(axis) * r);
            }
        }
        self.tails[k] = (cur, next);
        let to = init.inverse().transform_point3(next).try_normalize();
        let q = to.map_or(r, |to| {
            r * Quat::from_rotation_arc(j.child_t.normalize(), to)
        });
        self.rot[k] = Some(q);
        q
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avatar::model::{Model, Node};
    use crate::avatar::pose::Rest;
    use serde_json::json;
    use std::collections::HashMap;

    // 0 根 → 1 頭髮（往 +X 長 0.1）→ 2 尾巴；可選一顆碰撞球掛在根上
    fn hair(gravity: f32, stiffness: f32, ball: Option<([f32; 3], f32)>) -> Model {
        let node = |parent, t| Node {
            parent,
            t,
            r: Quat::IDENTITY,
            s: Vec3::ONE,
        };
        let nodes = vec![
            node(None, Vec3::ZERO),
            node(Some(0), Vec3::ZERO),
            node(Some(1), Vec3::X * 0.1),
        ];
        let mut sb = json!({"springs": [{"joints": [
            {"node": 1, "stiffness": stiffness, "gravityPower": gravity, "dragForce": 0.4},
            {"node": 2}
        ]}]});
        if let Some((o, r)) = ball {
            sb["colliders"] = json!([{"node": 0, "shape": {"sphere": {"offset": o, "radius": r}}}]);
            sb["colliderGroups"] = json!([{"colliders": [0]}]);
            sb["springs"][0]["colliderGroups"] = json!([0]);
        }
        let springs = parse(&json!({"extensions": {"VRMC_springBone": sb}}), |i| {
            nodes.get(i).map(|n| n.t)
        });
        Model {
            nodes,
            humanoid: Default::default(),
            meshes: vec![],
            skins: vec![],
            materials: vec![],
            images: vec![],
            expressions: Default::default(),
            eyes: None,
            springs,
        }
    }

    fn run(m: &Model, frames: usize) -> Vec3 {
        let rest = Rest::new(m);
        let mut st = State::new(&m.springs, m.nodes.len());
        let mut w = vec![];
        for _ in 0..frames {
            w = rest.world_springs(m, &HashMap::new(), &mut st, 1.0 / 30.0);
        }
        w[2].transform_point3(Vec3::ZERO)
    }

    // mutation：拿掉重力項 → 尾巴不會掉 → 紅；長度不夾回 → 第二個 assert 紅
    #[test]
    fn gravity_pulls_tail_down() {
        let tail = run(&hair(2.0, 0.0, None), 120);
        assert!(tail.y < -0.09, "{tail:?}");
        assert!((tail.length() - 0.1).abs() < 1e-4);
    }

    // 沒有重力時待在原本的方向（不會自己飄走）
    #[test]
    fn stays_at_rest_without_force() {
        let tail = run(&hair(0.0, 1.0, None), 120);
        assert!((tail - Vec3::X * 0.1).length() < 1e-4, "{tail:?}");
    }

    // mutation：拿掉碰撞 → 尾巴垂到正下方、整個穿進球裡 → 紅
    #[test]
    fn ball_blocks_tail() {
        let ball = [0.0, -0.1, 0.0];
        let tail = run(&hair(2.0, 0.0, Some((ball, 0.05))), 120);
        // 推出球外後再夾回骨頭長度，會陷回一點點（three-vrm 一樣）
        assert!((tail - Vec3::from(ball)).length() > 0.045, "{tail:?}");
        assert!(tail.y < -0.02 && tail.x > 0.03, "{tail:?}");
    }
}
