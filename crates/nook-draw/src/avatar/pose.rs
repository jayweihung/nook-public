//! 擺姿勢：骨頭轉角（照 three-vrm 正規化骨架的意思）→ 每根骨頭的世界矩陣 → 蒙皮矩陣；表情權重 → morph 後的頂點。
use std::collections::HashMap;

use glam::{Mat4, Quat};

use super::model::Model;
use super::spring;

/// 一次算好、每幀共用的東西：節點的計算順序（父在子前）、靜止姿勢下每個節點父節點的世界旋轉
pub struct Rest {
    order: Vec<usize>,
    parent_world_rot: Vec<Quat>,
}

impl Rest {
    pub fn new(m: &Model) -> Rest {
        let n = m.nodes.len();
        let mut order = Vec::with_capacity(n);
        let mut done = vec![false; n];
        for i in 0..n {
            let mut chain = vec![];
            let mut c = Some(i);
            while let Some(k) = c {
                if done[k] {
                    break;
                }
                chain.push(k);
                c = m.nodes[k].parent;
            }
            for &k in chain.iter().rev() {
                done[k] = true;
                order.push(k);
            }
        }
        let mut world_rot = vec![Quat::IDENTITY; n];
        let mut parent_world_rot = vec![Quat::IDENTITY; n];
        for &i in &order {
            let p = m.nodes[i]
                .parent
                .map(|p| world_rot[p])
                .unwrap_or(Quat::IDENTITY);
            parent_world_rot[i] = p;
            world_rot[i] = p * m.nodes[i].r;
        }
        Rest {
            order,
            parent_world_rot,
        }
    }

    /// 每個節點的世界矩陣。turns：骨頭名 → 轉角（模型座標軸，跟 three-vrm 的 normalized bone 一樣），
    /// 套法照 three-vrm VRMHumanoidRig.update：raw.local = P⁻¹ · q · P · rest.local（P＝靜止時父節點的世界旋轉）
    pub fn world(&self, m: &Model, turns: &HashMap<&str, Quat>) -> Vec<Mat4> {
        self.compose(m, &self.locals(m, turns))
    }

    fn locals(&self, m: &Model, turns: &HashMap<&str, Quat>) -> Vec<Quat> {
        let mut local_rot: Vec<Quat> = m.nodes.iter().map(|n| n.r).collect();
        for (name, q) in turns {
            if let Some(&i) = m.humanoid.get(*name) {
                let p = self.parent_world_rot[i];
                local_rot[i] = p.inverse() * *q * p * m.nodes[i].r;
            }
        }
        local_rot
    }

    fn compose(&self, m: &Model, local_rot: &[Quat]) -> Vec<Mat4> {
        let mut world = vec![Mat4::IDENTITY; m.nodes.len()];
        for &i in &self.order {
            let n = &m.nodes[i];
            let local = Mat4::from_scale_rotation_translation(n.s, local_rot[i], n.t);
            world[i] = n.parent.map(|p| world[p]).unwrap_or(Mat4::IDENTITY) * local;
        }
        world
    }

    /// 跟 world 一樣，再加上彈簧骨走 dt 秒。第一段用上一幀的彈簧轉角算出碰撞球的位置，
    /// 第二段照父在子前的順序，每根彈簧骨用父節點這一幀的位置算新轉角（three-vrm 也是父先子後）
    pub fn world_springs(
        &self,
        m: &Model,
        turns: &HashMap<&str, Quat>,
        st: &mut spring::State,
        dt: f32,
    ) -> Vec<Mat4> {
        let mut local_rot = self.locals(m, turns);
        for (j, q) in m.springs.joints.iter().zip(&st.rot) {
            if let Some(q) = q {
                local_rot[j.node] = *q;
            }
        }
        let first = self.compose(m, &local_rot);
        st.start(&m.springs, &first);
        if dt <= 0.0 {
            return first;
        }
        let mut world = vec![Mat4::IDENTITY; m.nodes.len()];
        for &i in &self.order {
            let n = &m.nodes[i];
            let parent = n.parent.map(|p| world[p]).unwrap_or(Mat4::IDENTITY);
            if let Some(k) = st.by_node[i] {
                local_rot[i] = st.step(&m.springs, k, (n.t, n.r, n.s), parent, &first, dt);
            }
            world[i] = parent * Mat4::from_scale_rotation_translation(n.s, local_rot[i], n.t);
        }
        world
    }
}

/// 蒙皮矩陣：每個 skin 一串（joint 的世界矩陣 × inverse bind）
pub fn joint_matrices(m: &Model, world: &[Mat4]) -> Vec<Vec<Mat4>> {
    m.skins
        .iter()
        .map(|s| {
            s.joints
                .iter()
                .zip(&s.inverse_bind)
                .map(|(&j, ib)| world[j] * *ib)
                .collect()
        })
        .collect()
}

/// 每個 mesh 每個 morph 的權重：表情權重 × 表情裡寫的權重，加總、夾在 0–1
pub fn morph_weights(m: &Model, faces: &[(&str, f32)]) -> Vec<Vec<f32>> {
    let mut w: Vec<Vec<f32>> = m
        .meshes
        .iter()
        .map(|me| vec![0.0; me.prims.first().map_or(0, |p| p.targets.len())])
        .collect();
    for (name, k) in faces {
        if *k == 0.0 {
            continue;
        }
        for &(node, idx, bw) in m.expressions.get(*name).into_iter().flatten() {
            if let Some(mi) = m.meshes.iter().position(|me| me.node == node) {
                if let Some(x) = w[mi].get_mut(idx) {
                    *x = (*x + k * bw).clamp(0.0, 1.0);
                }
            }
        }
    }
    w
}

/// 套 morph 後的位置和法線（只算有權重的 target）
pub fn morphed(p: &super::model::Prim, weights: &[f32]) -> (Vec<[f32; 3]>, Vec<[f32; 3]>) {
    let mut pos = p.positions.clone();
    let mut nor = p.normals.clone();
    for (k, &w) in weights.iter().enumerate() {
        if w == 0.0 {
            continue;
        }
        let (dp, dn) = &p.targets[k];
        for i in 0..pos.len() {
            for c in 0..3 {
                pos[i][c] += w * dp[i][c];
                nor[i][c] += w * dn[i][c];
            }
        }
    }
    (pos, nor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avatar::model::{Model, Node};
    use glam::Vec3;

    fn chain() -> Model {
        // 0 根 → 1 上臂（往 +X 0.1）→ 2 手（再往 +X 0.1）；上臂靜止時自己轉了 90°（像 VRoid 骨頭帶旋轉）
        let node = |parent, t: Vec3, r| Node {
            parent,
            t,
            r,
            s: Vec3::ONE,
        };
        Model {
            nodes: vec![
                node(None, Vec3::ZERO, Quat::IDENTITY),
                node(Some(0), Vec3::X * 0.1, Quat::from_rotation_y(1.0)),
                node(
                    Some(1),
                    Quat::from_rotation_y(1.0).inverse() * Vec3::X * 0.1,
                    Quat::IDENTITY,
                ),
            ],
            humanoid: [("leftUpperArm".to_string(), 1)].into(),
            meshes: vec![],
            skins: vec![],
            materials: vec![],
            images: vec![],
            expressions: Default::default(),
            eyes: None,
            springs: Default::default(),
        }
    }

    // mutation：不管靜止旋轉直接蓋掉 / 轉角套在自己的軸而不是模型軸 → 紅
    #[test]
    fn turn_is_in_model_axes() {
        let m = chain();
        let rest = Rest::new(&m);
        let still = rest.world(&m, &HashMap::new());
        let hand = |w: &[Mat4]| w[2].transform_point3(Vec3::ZERO);
        assert!((hand(&still) - Vec3::X * 0.2).length() < 1e-5);
        // 照網頁：leftUpperArm 繞模型的 Z 轉 −1.35 → 手臂往下
        let down = rest.world(&m, &[("leftUpperArm", Quat::from_rotation_z(-1.35))].into());
        let h = hand(&down);
        assert!(h.y < -0.09, "{h:?}");
        assert!(((h - Vec3::X * 0.1).length() - 0.1).abs() < 1e-5);
    }
}
