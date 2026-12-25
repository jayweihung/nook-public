//! 先猜再看（#1194）：撥了旋鈕先不給看新的曲線，自己在圖上畫一條，再疊上真的。
//! 先預測再看的人學得比較多，只看的跟沒看差不多（Crouch 等 2004，物理課）。

use super::live::{cross, line};
use crate::scope::Load;

/// 一條猜的：點照時間排好
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Guess {
    pub(super) pts: Vec<(f64, f64)>,
    /// 看過答案了
    pub(super) shown: bool,
}

impl Guess {
    /// 放一點；`gap` 以內的舊點換掉，拖著畫才不會一堆點疊在一起
    pub(super) fn put(&mut self, t: f64, v: f64, gap: f64) {
        self.pts.retain(|p| (p.0 - t).abs() >= gap);
        let i = self.pts.partition_point(|p| p.0 < t);
        self.pts.insert(i, (t, v));
    }

    /// 畫成一條線：從跳之前的電壓接過來，最後一點之後就平的
    pub(super) fn line(&self, win: (f64, f64), edge: f64, y0: f64) -> Vec<(f64, f64)> {
        let Some(end) = self.pts.last() else {
            return vec![];
        };
        let mut out = vec![(win.0, y0)];
        if self.pts[0].0 > edge {
            out.push((edge, y0));
        }
        out.extend(&self.pts);
        out.push((win.1, end.1));
        out
    }

    /// 跟真的比：各自多久過一半
    pub(super) fn judge(
        line_: &[(f64, f64)],
        real: &Load,
        vdd: f64,
        edge: f64,
        up: bool,
    ) -> String {
        let half = vdd / 2.;
        let (t, v): (Vec<f64>, Vec<f64>) = line_.iter().copied().unzip();
        let Some(out) = real.signals.iter().find(|s| !s.input) else {
            return String::new();
        };
        let ps = |t: &[f64], v: &[f64]| Some((cross(t, v, half, up, edge)? - edge) * 1000.);
        let Some(b) = ps(&real.t, &out.v).filter(|b| *b > 0.) else {
            return "這是真的曲線，跟你畫的比比看".into();
        };
        let Some(a) = ps(&t, &v).filter(|a| *a > 0.) else {
            return format!("你畫的沒有過一半；真的 {b:.0} ps 就過一半了");
        };
        // 過一半之後猜得像不像，看同一刻差幾伏特
        let far = (out.v.iter().zip(&real.t))
            .filter(|(_, x)| **x >= edge && **x <= t[t.len() - 1])
            .map(|(y, x)| (y - line(&t, &v, *x)).abs())
            .fold(0., f64::max);
        let head = format!("到一半：你猜 {a:.0} ps，真的 {b:.0} ps");
        let r = b / a;
        match (r.ln().abs() < 0.18, far < vdd * 0.15) {
            (true, true) => format!("{head}，整條都很像"),
            (true, _) => format!("{head}，快慢猜對了，彎的樣子再看看（最多差 {far:.1} V）"),
            _ if r > 1. => format!("{head}，比你想的慢 {r:.1} 倍"),
            _ => format!("{head}，比你想的快 {:.1} 倍", 1. / r),
        }
    }
}
