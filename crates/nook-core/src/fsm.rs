//! 狀態圖（#1121）：範例說好哪條訊號是狀態、每個值叫什麼（後端 `GET /eda/examples/{id}` 的 `fsm`），
//! 這裡從波形算出某一刻在哪個狀態、剛走哪條、去過哪些。畫由 nook-draw 的 `fsm::Fsm` 做（core 不依賴 nook-draw）。

use serde::Deserialize;

use crate::api::lenient;
use crate::wave::{sig_at, SigId, Wave};

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Spec {
    /// 哪個波形檔
    pub wave: String,
    /// 狀態那條訊號的完整路徑
    pub sig: String,
    #[serde(deserialize_with = "lenient")]
    pub states: Vec<State>,
    /// 自己跳回自己的不寫
    #[serde(deserialize_with = "lenient")]
    pub edges: Vec<Edge>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct State {
    pub v: u64,
    /// 算同一個狀態的其他值（計數器從 9 數到 2 都是「資料」）
    #[serde(default)]
    pub also: Vec<u64>,
    pub name: String,
    #[serde(default)]
    pub note: String,
}

/// 從哪個值到哪個值、什麼時候走
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Edge {
    pub from: u64,
    pub to: u64,
    #[serde(default)]
    pub when: String,
}

/// 接上一個波形檔的狀態圖
#[derive(Clone, Debug, PartialEq)]
pub struct Machine {
    pub sig: SigId,
    pub states: Vec<State>,
    /// (從第幾個狀態, 到第幾個, 條件)
    pub edges: Vec<(usize, usize, String)>,
    /// 換狀態的時刻，照時間排；沒列在圖上的值（還沒重設的 x）是 None
    track: Vec<(u64, Option<usize>)>,
}

/// 某一刻：在哪個狀態、剛走 `edges` 的第幾條、去過哪些
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Now {
    pub state: Option<usize>,
    pub edge: Option<usize>,
    pub seen: Vec<bool>,
}

impl Machine {
    /// `file` 接得上才有：檔名對、找得到那條訊號、真的走進過圖上的狀態
    pub fn load(w: &mut Wave, file: &str, spec: &Spec) -> Option<Machine> {
        if spec.wave != file {
            return None;
        }
        let sig = sig_at(w.tree(), &spec.sig)?;
        let find = |v: u64| (spec.states.iter()).position(|s| s.v == v || s.also.contains(&v));
        let edges = (spec.edges.iter())
            .filter_map(|e| Some((find(e.from)?, find(e.to)?, e.when.clone())))
            .collect();
        let mut track: Vec<(u64, Option<usize>)> = vec![];
        for (t, v) in w.numbers(sig).ok()? {
            let at = v.and_then(find);
            if track.last().is_none_or(|l| l.1 != at) {
                track.push((t, at));
            }
        }
        track.iter().any(|x| x.1.is_some()).then(|| Machine {
            sig,
            states: spec.states.clone(),
            edges,
            track,
        })
    }

    pub fn at(&self, t: u64) -> Now {
        let n = self.track.partition_point(|x| x.0 <= t);
        let mut seen = vec![false; self.states.len()];
        for s in self.track[..n].iter().filter_map(|x| x.1) {
            seen[s] = true;
        }
        let state = n.checked_sub(1).and_then(|i| self.track[i].1);
        let from = n.checked_sub(2).and_then(|i| self.track[i].1);
        let edge = (from.zip(state))
            .and_then(|(a, b)| self.edges.iter().position(|e| (e.0, e.1) == (a, b)));
        Now { state, edge, seen }
    }

    /// 下一次走進第 `i` 個狀態是什麼時候；後面沒有了就從頭找，整段都沒進去過是 None
    pub fn enter(&self, i: usize, t: u64) -> Option<u64> {
        let mut hits = (self.track.iter()).filter(|x| x.1 == Some(i)).map(|x| x.0);
        hits.clone().find(|&x| x > t).or_else(|| hits.next())
    }

    fn label(&self, i: usize) -> String {
        match &self.states[i] {
            s if s.note.is_empty() => format!("「{}」", s.name),
            s => format!("「{}」（{}）", s.name, s.note),
        }
    }

    /// 圖下面那一行：現在在哪、剛剛怎麼來的、接下來等什麼
    pub fn say(&self, t: u64) -> String {
        let now = self.at(t);
        let Some(s) = now.state else {
            return "這一刻還沒進到圖上的狀態".into();
        };
        let mut out = format!("現在在{}", self.label(s));
        if let Some((from, _, when)) = now.edge.map(|i| &self.edges[i]) {
            out += &format!("，剛從「{}」過來", self.states[*from].name);
            if !when.is_empty() {
                out += &format!("：{when}");
            }
        }
        for (_, to, when) in self.edges.iter().filter(|e| e.0 == s && !e.2.is_empty()) {
            out += &format!("；接著去「{}」：{when}", self.states[*to].name);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VCD: &str = "$timescale 1ns $end
$scope module Top $end
$scope module t $end
$var reg 4 s left [3:0] $end
$upscope $end
$upscope $end
$enddefinitions $end
#0
bx s
#10
b0 s
#20
b1001 s
#30
b1000 s
#40
b1 s
#50
b0 s
#60
b0 s
";

    fn spec() -> Spec {
        serde_json::from_str(
            r#"{"wave":"a.vcd","sig":"Top.t.left",
            "states":[{"v":0,"name":"閒置","note":"等 start"},{"v":9,"also":[8,7],"name":"資料"},{"v":1,"name":"停止"},{"v":3,"name":"沒去過"},{"壞":1}],
            "edges":[{"from":0,"to":9,"when":"start＝1"},{"from":9,"to":1,"when":"送完"},{"from":1,"to":0},{"from":0,"to":77,"when":"沒這個狀態"}]}"#,
        )
        .unwrap()
    }

    fn wave() -> Wave {
        let p = std::env::temp_dir().join(format!("nook-fsm-{}.vcd", std::process::id()));
        std::fs::write(&p, VCD).unwrap();
        let w = Wave::open(&p).unwrap();
        let _ = std::fs::remove_file(&p);
        w
    }

    // mutation：also 不比 → 30 那刻是 None；partition 用 < → 換的那一刻還是上一個；同一格的值不併 → 剛走的箭頭不見
    #[test]
    fn 游標那一刻在哪個狀態_剛走哪條_去過哪些() {
        let mut w = wave();
        assert_eq!(Machine::load(&mut w, "b.vcd", &spec()), None);
        let gone = Spec {
            sig: "Top.t.nothing".into(),
            ..spec()
        };
        assert_eq!(Machine::load(&mut w, "a.vcd", &gone), None);
        let m = Machine::load(&mut w, "a.vcd", &spec()).unwrap();
        assert_eq!((m.states.len(), m.edges.len()), (4, 3));
        let at = |t| {
            let n = m.at(t);
            (n.state, n.edge, n.seen.iter().filter(|x| **x).count())
        };
        assert_eq!(at(5), (None, None, 0));
        assert_eq!(at(10), (Some(0), None, 1));
        assert_eq!(at(20), (Some(1), Some(0), 2));
        assert_eq!(at(35), (Some(1), Some(0), 2));
        assert_eq!(at(40), (Some(2), Some(1), 3));
        assert_eq!(at(99), (Some(0), Some(2), 3));

        assert_eq!(m.say(5), "這一刻還沒進到圖上的狀態");
        assert_eq!(
            m.say(35),
            "現在在「資料」，剛從「閒置」過來：start＝1；接著去「停止」：送完"
        );
        assert_eq!(
            m.say(50),
            "現在在「閒置」（等 start），剛從「停止」過來；接著去「資料」：start＝1"
        );

        // 點狀態：往後找下一次，後面沒有就從頭
        assert_eq!(m.enter(0, 10), Some(50));
        assert_eq!(m.enter(0, 50), Some(10));
        assert_eq!(m.enter(1, 0), Some(20));
        assert_eq!(m.enter(3, 0), None);
    }
}
