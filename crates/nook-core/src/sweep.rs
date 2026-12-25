//! 改數值馬上看（#1147）：負載、電阻、電晶體大小每一種組合，模擬機都先用 ngspice 算好跟範例放在一起；
//! 這裡只管現在撥到哪一格、上一格是哪個、差多少，不套公式、不補沒算的組合。電腦、手機同一份。

use serde::Deserialize;

use crate::api::lenient;
use crate::scope::{self, Load, ROWS};

/// 範例的 `sweep`
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Spec {
    pub cell: String,
    pub vdd: f64,
    pub corner: String,
    pub temp_c: f64,
    #[serde(deserialize_with = "lenient")]
    pub knobs: Vec<Knob>,
    #[serde(deserialize_with = "lenient")]
    pub runs: Vec<Run>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Knob {
    pub key: String,
    pub name: String,
    pub unit: String,
    pub values: Vec<f64>,
    /// 一開始在第幾格
    pub start: usize,
    /// 這個旋鈕是什麼、為什麼會變
    pub why: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Run {
    /// 每個旋鈕在第幾格
    pub at: Vec<usize>,
    #[serde(flatten)]
    pub curve: Load,
}

impl Knob {
    /// 寫在畫面上的值：`5 fF`、`20 kΩ`
    pub fn text(&self, i: usize) -> String {
        let Some(&v) = self.values.get(i) else {
            return "—".into();
        };
        let (v, unit) = match self.unit.as_str() {
            "Ω" if v >= 1000. => (v / 1000., "kΩ"),
            "fF" if v >= 1000. => (v / 1000., "pF"),
            u => (v, u),
        };
        format!("{v} {unit}").trim_end().to_string()
    }
}

impl Spec {
    /// 旋鈕讀得懂、有曲線才給開（每次畫分頁列都會問，不逐點核）
    pub fn ok(&self) -> bool {
        let k = &self.knobs;
        !k.is_empty()
            && !self.runs.is_empty()
            && self.vdd.is_finite()
            && self.vdd > 0.
            && (k.iter())
                .all(|k| k.start < k.values.len() && k.values.iter().all(|v| v.is_finite()))
    }
}

impl Spec {
    /// 這個組合算過、曲線讀得懂
    pub fn has(&self, at: &[usize]) -> bool {
        (self.runs.iter()).any(|r| r.at == at && r.curve.sound())
    }
}

/// 量測表的一列
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub key: &'static str,
    pub name: &'static str,
    /// 怎麼量的
    pub how: &'static str,
    pub now: String,
    pub before: Option<String>,
}

/// 開著的一份：撥到哪、上一格
#[derive(Clone, Debug)]
pub struct Sweep {
    spec: Spec,
    at: Vec<usize>,
    was: Option<Vec<usize>>,
}

impl Sweep {
    /// 旋鈕或曲線讀不懂的不給開
    pub fn new(mut spec: Spec) -> Option<Self> {
        spec.runs.retain(|r| r.curve.sound());
        spec.ok().then(|| Self {
            at: spec.knobs.iter().map(|k| k.start).collect(),
            spec,
            was: None,
        })
    }

    pub fn spec(&self) -> &Spec {
        &self.spec
    }

    /// 條件一行；電阻電容那種沒有元件、製程的就不寫
    pub fn setup(&self) -> String {
        let s = &self.spec;
        let corner = if s.corner.is_empty() {
            String::new()
        } else {
            format!("製程 {}", s.corner)
        };
        let all = [
            s.cell.clone(),
            format!("電源 {} V", s.vdd),
            corner,
            format!("{} °C", s.temp_c),
        ];
        let some: Vec<String> = all.into_iter().filter(|x| !x.is_empty()).collect();
        some.join(" · ")
    }

    /// 第 k 個旋鈕在第幾格
    pub fn at(&self, k: usize) -> usize {
        self.at.get(k).copied().unwrap_or(0)
    }

    fn curve(&self, at: &[usize]) -> Option<&Load> {
        (self.spec.runs.iter())
            .find(|r| r.at == at)
            .map(|r| &r.curve)
    }

    /// 現在這一格的曲線；這個組合沒有算是 None
    pub fn now(&self) -> Option<&Load> {
        self.curve(&self.at)
    }

    /// 上一格的曲線（留成淡線）
    pub fn before(&self) -> Option<&Load> {
        self.curve(self.was.as_deref()?)
    }

    /// 撥一個旋鈕；沒動、沒那一格回 false。現在這格沒有算的不留成上一格
    pub fn set(&mut self, k: usize, i: usize) -> bool {
        let Some(knob) = self.spec.knobs.get(k) else {
            return false;
        };
        if i >= knob.values.len() || self.at[k] == i {
            return false;
        }
        if self.now().is_some() {
            self.was = Some(self.at.clone());
        }
        self.at[k] = i;
        true
    }

    /// 動手題：直接擺到 `at` 這一組，`from`（題目說的原本那組）留成淡線；題目沒說原本就不比，免得跟解說打架。沒算過的不動
    pub fn show(&mut self, from: Option<&[usize]>, at: Option<&[usize]>) {
        self.reset();
        let from = from.filter(|a| self.spec.has(a));
        if let Some(from) = from {
            self.at = from.to_vec();
        }
        if let Some(at) = at.filter(|a| self.spec.has(a) && **a != self.at) {
            let was = std::mem::replace(&mut self.at, at.to_vec());
            self.was = from.map(|_| was);
        }
    }

    /// 回到一開始的樣子
    pub fn reset(&mut self) {
        self.at = self.spec.knobs.iter().map(|k| k.start).collect();
        self.was = None;
    }

    pub fn moved(&self) -> bool {
        (self.spec.knobs.iter().zip(&self.at)).any(|(k, a)| k.start != *a)
    }

    /// 兩條線一起看的時間：長的那條看得完
    pub fn range(&self) -> Option<(f64, f64)> {
        let all = [self.now(), self.before()].into_iter().flatten();
        all.filter_map(Load::range)
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    }

    /// 畫面看哪一段：選了量測就放大到量的那段（兩條線的都放得下），沒選、沒量到的看整段
    pub fn win(&self, key: Option<&str>) -> Option<(f64, f64)> {
        let all = self.range()?;
        let marks = [self.now(), self.before()].into_iter().flatten();
        let m = key.and_then(|k| {
            (marks.filter_map(|l| l.mark(k)))
                .map(|m| (m.t0, m.t1))
                .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
        });
        Some(m.map_or(all, |(a, b)| scope::around(a, b, all)))
    }

    /// 題目在講的那一項（後端的 `sweep_row`，`rise_ps` 這種）；沒寫、沒量到的照剛打開那樣挑
    pub fn pick(&self, row: &str) -> Option<&'static str> {
        let row = row.trim_end_matches("_ps");
        let l = self.now()?;
        (ROWS.iter().map(|r| r.0))
            .find(|k| *k == row && l.measure.get(k).is_some())
            .or_else(|| self.first())
    }

    /// 剛打開先放大到最早發生的那一項：整段裡看不出差多少
    pub fn first(&self) -> Option<&'static str> {
        let l = self.now()?;
        let mark = |k: &'static str| Some((k, l.mark(k)?.t0));
        (ROWS.iter().filter_map(|r| mark(r.0)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|m| m.0)
    }

    /// 「問 Natasha 為什麼」送的那句
    pub fn ask(&self, pick: Option<&str>) -> String {
        let how = "先用生活裡的比喻講，再說電路裡真的發生什麼事，最後說設計晶片的人會怎麼處理。";
        match (self.turned(), self.now()) {
            (Some(_), Some(_)) => format!("我撥了{}。為什麼會這樣？{how}", self.say(pick)),
            _ => format!("這幾個旋鈕各會讓電路怎麼變快變慢？{how}"),
        }
    }

    /// 變了什麼：`負載 5 fF → 20 fF`
    fn turned(&self) -> Option<String> {
        let was = self.was.as_ref()?;
        let v: Vec<String> = (self.spec.knobs.iter().zip(was).zip(&self.at))
            .filter(|((_, a), b)| a != b)
            .map(|((k, a), b)| format!("{} {} → {}", k.name, k.text(*a), k.text(*b)))
            .collect();
        (!v.is_empty()).then(|| v.join("、"))
    }

    /// 量測表的一列：現在、上一格；兩格都沒量到的列不寫
    pub fn rows(&self) -> Vec<Row> {
        let (now, was) = (self.now(), self.before());
        let text = |l: Option<&Load>, k| l.map(|l| l.measure.text(k)).filter(|s| s != "—");
        (ROWS.iter())
            .filter_map(|&(key, name, how)| {
                let (a, before) = (text(now, key), text(was, key));
                (a.is_some() || before.is_some()).then(|| Row {
                    key,
                    name,
                    how,
                    now: a.unwrap_or("—".into()),
                    before,
                })
            })
            .collect()
    }

    /// 差多少寫成一句：講放大的那一項，沒選就講差最多倍的；沒撥過寫怎麼玩
    pub fn say(&self, pick: Option<&str>) -> String {
        if self.now().is_none() {
            return "這個組合沒有算，換一格看看".into();
        }
        let Some(turned) = self.turned() else {
            return "撥旋鈕，曲線會馬上變；上一條留成淡線給你比".into();
        };
        let (Some(a), Some(b)) = (self.before(), self.now()) else {
            return turned;
        };
        let best = (ROWS.iter())
            .filter(|(k, ..)| !k.starts_with('v'))
            .filter_map(|(k, name, _)| {
                let (x, y) = (a.measure.get(k)?, b.measure.get(k)?);
                (x > 0. && y > 0.).then(|| ((y / x).ln().abs(), *k, *name, y / x))
            })
            .max_by(|p, q| {
                ((Some(p.1) == pick).cmp(&(Some(q.1) == pick))).then(p.0.total_cmp(&q.0))
            });
        match best {
            None => turned,
            Some((d, ..)) if d < 0.01 => format!("{turned}：快慢幾乎沒變"),
            Some((d, k, name, r)) => format!(
                "{turned}：{name}從 {} 變 {}，{}",
                a.measure.text(k),
                b.measure.text(k),
                match (r > 1., d < 0.18) {
                    // 差不到兩成寫幾倍會變「1.0 倍」，改寫百分比
                    (true, true) => format!("慢了 {:.0}%", (r - 1.) * 100.),
                    (true, _) => format!("慢了 {r:.1} 倍"),
                    (_, true) => format!("快了 {:.0}%", (1. / r - 1.) * 100.),
                    _ => format!("快了 {:.1} 倍", 1. / r),
                }
            ),
        }
    }

    /// 給 Natasha 的：條件、每個旋鈕撥到哪、現在和上一格的量測
    pub fn tell(&self, max: usize) -> String {
        let s = &self.spec;
        let mut out = format!(
            "改數值馬上看（每一格都是 ngspice 先算好的電壓曲線）：{}\n",
            self.setup()
        );
        let place = |at: &[usize]| -> String {
            let v: Vec<String> = (s.knobs.iter().zip(at))
                .map(|(k, i)| format!("{} {}", k.name, k.text(*i)))
                .collect();
            v.join("、")
        };
        let list = |l: &Load| -> String {
            let v: Vec<String> = (ROWS.iter())
                .filter(|(k, ..)| l.measure.get(k).is_some())
                .map(|(k, name, _)| format!("{name} {}", l.measure.text(k)))
                .collect();
            v.join("、")
        };
        out += &format!("他現在撥到：{}\n", place(&self.at));
        out += &match self.now() {
            Some(l) => format!("量到：{}\n", list(l)),
            None => "這個組合沒有算\n".into(),
        };
        if let (Some(w), Some(l)) = (&self.was, self.before()) {
            out += &format!("上一格是：{}\n量到：{}\n", place(w), list(l));
        }
        out.chars().take(max).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(at: [usize; 2], fall: f64, end: f64) -> serde_json::Value {
        json!({"at": at, "t": [0, end],
               "signals": [{"name": "A", "input": true, "v": [0, 1.8]},
                           {"name": "Y", "input": false, "v": [1.8, 0]}],
               "measure": {"delay_fall_ps": fall, "fall_ps": 20, "vmax": 1.8},
               "marks": []})
    }

    fn sweep() -> Sweep {
        let v = json!({
            "cell": "inv", "vdd": 1.8, "corner": "tt", "temp_c": 27,
            "knobs": [
                {"key": "load_ff", "name": "負載", "unit": "fF", "values": [1, 5, 20], "start": 1},
                {"key": "r_ohm", "name": "走線電阻", "unit": "Ω", "values": [0, 5000], "start": 0}
            ],
            "runs": [run([0, 0], 20., 1.), run([1, 0], 30., 1.), run([2, 0], 90., 2.),
                     run([2, 1], 90.1, 2.), {"at": [0, 1], "t": [0, 0], "signals": []}, {"at": "x"}]
        });
        Sweep::new(serde_json::from_value(v).unwrap()).unwrap()
    }

    // mutation：撥了不記上一格 → 淡線沒有；倍數寫反 → 「快了」
    #[test]
    fn 撥一格_跟上一格比() {
        let mut s = sweep();
        assert!(s.before().is_none() && !s.moved());
        assert!(!s.set(0, 1), "沒動不算");
        assert!(!s.set(0, 3) && !s.set(9, 0));
        assert!(s.set(0, 2) && s.moved());
        assert_eq!(s.range(), Some((0., 2.)));
        assert_eq!(
            s.say(None),
            "負載 5 fF → 20 fF：往下的延遲從 30.0 ps 變 90.0 ps，慢了 3.0 倍"
        );
        assert!(s
            .ask(None)
            .starts_with("我撥了負載 5 fF → 20 fF：往下的延遲"));
        assert!(s.set(0, 0));
        assert!(s.say(None).ends_with("快了 4.5 倍"), "{}", s.say(None));
        let r = s.rows();
        assert_eq!(r.len(), 3, "沒量到的列不寫");
        assert_eq!(
            (r[0].now.as_str(), r[0].before.as_deref()),
            ("20.0 ps", Some("90.0 ps"))
        );
        s.reset();
        assert!(!s.moved() && s.before().is_none());
    }

    // mutation：不留一開始那組 → 答完看不出差在哪；沒算過的照擺 → 整張空的
    #[test]
    fn 答完擺到那一組_原本的留成淡線() {
        let mut s = sweep();
        s.set(0, 0);
        s.show(None, Some(&[2, 0]));
        assert_eq!((s.at(0), s.at(1)), (2, 0));
        assert!(s.before().is_none(), "題目沒說原本是哪組：不拿一開始的來比");
        s.show(Some(&[2, 0]), Some(&[1, 0]));
        assert!(
            s.say(None).starts_with("負載 20 fF → 5 fF："),
            "照題目說的原本比"
        );
        s.show(Some(&[2, 0]), None);
        assert!(s.at(0) == 2 && s.before().is_none(), "還沒答：擺在原本那組");
        s.show(Some(&[9]), Some(&[0, 1]));
        assert!(!s.moved() && s.before().is_none(), "沒算過的不擺");
        assert_eq!(s.pick("fall_ps"), Some("fall"), "題目講哪一項就看哪一項");
        assert_eq!((s.pick(""), s.pick("rise_ps")), (s.first(), s.first()));
    }

    #[test]
    fn 沒算的組合說清楚_不留成上一格() {
        let mut s = sweep();
        assert!(s.set(1, 1));
        assert!(s.now().is_none() && s.say(None).contains("沒有算"));
        assert!(s.set(0, 2), "從沒算的那格再撥");
        assert_eq!(
            s.say(None),
            "負載 5 fF → 20 fF、走線電阻 0 Ω → 5 kΩ：往下的延遲從 30.0 ps 變 90.1 ps，慢了 3.0 倍"
        );
        assert!(s.set(1, 0));
        assert!(s.say(None).ends_with("快慢幾乎沒變"));
        // 差一點點寫百分比，不寫「1.0 倍」
        for (from, to, want) in [
            (14.8, 15.5, "慢了 5%"),
            (15.5, 14.8, "快了 5%"),
            (10., 12., "慢了 1.2 倍"),
        ] {
            let mut s = sweep();
            for (i, ps) in [(1, from), (2, to)] {
                let r = json!({"at": [i, 0], "t": [0, 1], "signals": [], "measure": {"delay_fall_ps": ps}});
                let l: Load = serde_json::from_value(r).unwrap();
                let old = s.spec.runs.iter_mut().find(|r| r.at == [i, 0]).unwrap();
                old.curve.measure = l.measure;
            }
            assert!(s.set(0, 2));
            assert!(s.say(None).ends_with(want), "{}", s.say(None));
        }
    }

    // mutation：只看現在這條的那段 → 上一條比較慢的那段跑出畫面
    #[test]
    fn 放大到兩條都看得到() {
        let mut s = sweep();
        assert_eq!((s.first(), s.win(Some("fall"))), (None, Some((0., 1.))));
        for (r, t1) in s.spec.runs.iter_mut().zip([0.2, 0.3, 0.9, 0.9]) {
            r.curve.marks = vec![scope::Mark {
                kind: "fall".into(),
                t0: 0.1,
                t1,
            }];
        }
        assert_eq!(s.first(), Some("fall"));
        s.set(0, 2);
        s.set(0, 0);
        let (a, b) = s.win(Some("fall")).unwrap();
        assert!(a <= 0.1 && (0.9..=2.).contains(&b), "{a} {b}");
        assert_eq!(s.win(None), Some((0., 2.)));
    }

    #[test]
    fn 讀不懂的不開() {
        let ok = sweep().spec;
        for f in [
            |s: &mut Spec| s.knobs.clear(),
            |s: &mut Spec| s.runs.clear(),
            |s: &mut Spec| s.vdd = 0.,
            |s: &mut Spec| s.knobs[0].start = 3,
        ] {
            let mut s = ok.clone();
            f(&mut s);
            assert!(Sweep::new(s).is_none());
        }
        assert_eq!(sweep().spec.runs.len(), 4, "壞的曲線拿掉");
    }

    #[test]
    fn 給_natasha_的() {
        let mut s = sweep();
        s.set(0, 2);
        let t = s.tell(9999);
        assert!(t.contains("他現在撥到：負載 20 fF、走線電阻 0 Ω"), "{t}");
        assert!(t.contains("上一格是：負載 5 fF") && t.contains("往下的延遲 30.0 ps"));
        assert_eq!(s.tell(5).chars().count(), 5);
        assert_eq!(s.setup(), "inv · 電源 1.8 V · 製程 tt · 27 °C");
        (s.spec.cell, s.spec.corner) = Default::default();
        assert_eq!(s.setup(), "電源 1.8 V · 27 °C");
    }
}
