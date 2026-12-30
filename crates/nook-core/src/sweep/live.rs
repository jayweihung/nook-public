//! 拖著變（#1194）：一個電阻、一個電容的電路，中間的值 App 自己算，不用等模擬機。
//! 輸入一段一段是直線，所以電容的電壓有準確的式子，不用切小步慢慢加。
//! 給不給拖看對不對得上：這個範例每一格 ngspice 算好的曲線都要跟這裡算的一樣，差一格就不開。

use super::Spec;
use crate::scope::{Load, Mark, Measure, Signal};

/// 跟 ngspice 最多差多少（電源的幾分之幾）
const NEAR: f64 = 0.003;
/// 輸入每個轉折之間另外取幾點，曲線才是彎的
const STEPS: usize = 48;

/// 哪個旋鈕是電阻、哪個是電容
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Rc {
    r: usize,
    c: usize,
}

impl Rc {
    /// 剛好一個電阻、一個電容，而且每一格都對得上才有
    pub(super) fn of(spec: &Spec) -> Option<Self> {
        // 頻率響應每一格都是 ngspice 算的，沒有中間值可以現算
        if spec.kind == "ac" {
            return None;
        }
        let find = |u: &str| spec.knobs.iter().position(|k| k.unit == u);
        let me = Self {
            r: find("Ω")?,
            c: find("fF")?,
        };
        let plain = |k: &super::Knob| {
            k.values.len() > 1
                && k.values.iter().all(|v| *v > 0.)
                && k.values.windows(2).all(|w| w[0] < w[1])
        };
        let fits = |r: &super::Run| {
            let vals: Option<Vec<f64>> = (spec.knobs.iter().zip(&r.at))
                .map(|(k, i)| k.values.get(*i).copied())
                .collect();
            let one = |s: &Signal| {
                let tau = me.tau(vals.as_deref()?)?;
                let y = follow(&r.curve.t, input(&r.curve)?, tau, *s.v.first()?);
                let off = |(a, b): (&f64, &f64)| (a - b).abs() <= spec.vdd * NEAR;
                Some(y.iter().zip(&s.v).all(off))
            };
            let mut out = r.curve.signals.iter().filter(|s| !s.input);
            matches!((out.next().and_then(one), out.next()), (Some(true), None))
        };
        (spec.knobs.len() == 2
            && spec.knobs.iter().all(plain)
            && spec.runs.len() > 1
            && spec.runs.iter().all(fits))
        .then_some(me)
    }

    /// 時間常數（ns）：Ω × fF 是 10⁻¹⁵ 秒
    pub(super) fn tau(self, vals: &[f64]) -> Option<f64> {
        let t = vals.get(self.r)? * vals.get(self.c)? * 1e-6;
        (t.is_finite() && t > 0.).then_some(t)
    }

    /// 這組電阻、電容的曲線和量測；`like` 給輸入怎麼跳
    pub(super) fn curve(self, vals: &[f64], like: &Load, vdd: f64) -> Option<Load> {
        let tau = self.tau(vals)?;
        let vin = input(like)?;
        // 剛跳完那段彎得最兇：點照 tau 排密一點，過了十倍就幾乎是平的
        let mut t = like.t.clone();
        for w in like.t.windows(2) {
            let far = (w[1] - w[0]).min(tau * 10.);
            t.extend((1..STEPS).map(|k| w[0] + far * (k as f64 / STEPS as f64).powi(2)));
        }
        t.sort_by(f64::total_cmp);
        t.dedup_by(|a, b| *a - *b < 1e-9);
        let a: Vec<f64> = t.iter().map(|x| line(&like.t, vin, *x)).collect();
        let names = |input: bool| like.signals.iter().find(|s| s.input == input);
        let y = follow(&t, &a, tau, *names(false)?.v.first()?);
        let (measure, marks) = measure(&t, &a, &y, vdd);
        let sig = |s: &Signal, v| Signal { v, ..s.clone() };
        Some(Load {
            load_ff: vals[self.c],
            signals: vec![sig(names(true)?, a), sig(names(false)?, y)],
            t,
            measure,
            marks,
            ..Load::default()
        })
    }
}

fn input(l: &Load) -> Option<&[f64]> {
    l.signals.iter().find(|s| s.input).map(|s| &*s.v)
}

/// 兩點中間照直線
pub(super) fn line(t: &[f64], v: &[f64], x: f64) -> f64 {
    let i = t.partition_point(|a| *a < x);
    match (i.checked_sub(1), t.get(i)) {
        (Some(p), Some(b)) => v[p] + (v[i] - v[p]) * (x - t[p]) / (b - t[p]),
        (None, _) => v.first().copied().unwrap_or(0.),
        (Some(p), None) => v[p],
    }
}

/// 電容的電壓：每一段輸入是直線 a + s·t，解是「落後 s·τ 的直線」加上慢慢消失的差
fn follow(t: &[f64], a: &[f64], tau: f64, y0: f64) -> Vec<f64> {
    let mut y = y0;
    let mut out = vec![y0];
    for i in 1..t.len().min(a.len()) {
        let h = t[i] - t[i - 1];
        let lag = (a[i] - a[i - 1]) / h * tau;
        y = a[i] - lag + (y - a[i - 1] + lag) * (-h / tau).exp();
        out.push(y);
    }
    out
}

/// 從 `from` 之後第一次往上（或往下）過 `lv`
pub(super) fn cross(t: &[f64], v: &[f64], lv: f64, up: bool, from: f64) -> Option<f64> {
    (1..t.len().min(v.len())).find_map(|i| {
        let (a, b) = (v[i - 1], v[i]);
        let hit = if up {
            a < lv && b >= lv
        } else {
            a > lv && b <= lv
        };
        let x = t[i - 1] + (t[i] - t[i - 1]) * (lv - a) / (b - a);
        (hit && x >= from).then_some(x)
    })
}

/// 量法跟模擬機一樣：10%–90%、兩條線各過一半
fn measure(t: &[f64], a: &[f64], y: &[f64], vdd: f64) -> (Measure, Vec<Mark>) {
    let mut marks = vec![];
    let mut ps = |kind: &str, t0: Option<f64>, t1: Option<f64>| {
        let (t0, t1) = (t0?, t1?);
        marks.push(Mark {
            kind: kind.into(),
            t0,
            t1,
            ..Default::default()
        });
        Some((t1 - t0) * 1000.)
    };
    let first = f64::NEG_INFINITY;
    let at = |k: f64, up, from| cross(t, y, vdd * k, up, from);
    let up = at(0.1, true, first);
    let down = at(0.9, false, first);
    let (iu, id) = (
        cross(t, a, vdd / 2., true, first),
        cross(t, a, vdd / 2., false, first),
    );
    let m = Measure {
        rise_ps: ps("rise", up, up.and_then(|x| at(0.9, true, x))),
        fall_ps: ps("fall", down, down.and_then(|x| at(0.1, false, x))),
        delay_rise_ps: ps("delay_rise", iu, iu.and_then(|x| at(0.5, true, x))),
        delay_fall_ps: ps("delay_fall", id, id.and_then(|x| at(0.5, false, x))),
        vmax: y.iter().copied().reduce(f64::max),
        vmin: y.iter().copied().reduce(f64::min),
        ..Measure::default()
    };
    (m, marks)
}
