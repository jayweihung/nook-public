//! 會亮的板子和狀態圖放在一起（#1121）：寬的時候板子在左、狀態圖在右，窄的時候上下排。
//! 電腦版、手機用同一套位置，點的地方也從這裡換。

use qt_chart::render::text::TextMeasurer;
use qt_chart::render::Prim;

use crate::board::Board;
use crate::fsm::Fsm;
use crate::wave::WaveColors;

/// 狀態圖並排時最少、最多多寬
const FSM_MIN_W: f64 = 260.0;
const FSM_MAX_W: f64 = 460.0;
/// 疊著放、整塊不到這麼寬時（手機），狀態圖只用這麼寬
const STACK_W: f64 = 500.0;
const STACK_FSM_W: f64 = 300.0;
/// 為了一眼看完整張最多縮到幾倍：再小字看不清楚，改用捲的
const MIN_SCALE: f64 = 0.6;

/// 狀態圖和那一刻的樣子（[`Fsm::prims`] 的參數）
#[derive(Clone, Debug, Default, PartialEq)]
pub struct States {
    pub fsm: Fsm,
    pub now: Option<usize>,
    pub edge: Option<usize>,
    pub seen: Vec<bool>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bench {
    pub board: Board,
    pub states: Option<States>,
}

/// 點到哪裡
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    /// 第幾個零件、第幾位（[`Board::hit`]）
    Part(usize, Option<usize>),
    /// 第幾個狀態
    State(usize),
}

impl Bench {
    /// 狀態圖的左上角和寬
    fn place(&self, w: f64) -> (f64, f64, f64) {
        if self.board.parts.is_empty() {
            return (0.0, 0.0, w);
        }
        let x = self.board.width();
        if w - x >= FSM_MIN_W {
            (x, 0.0, (w - x).min(FSM_MAX_W))
        } else {
            // 疊在下面也不撐滿：寬了環會跟著變高，一眼看不到整張；手機的寬度再小一點
            let fw = w.min(if w < STACK_W { STACK_FSM_W } else { FSM_MAX_W });
            ((w - fw) / 2.0, self.board.height(w), fw)
        }
    }

    pub fn height(&self, w: f64, m: &dyn TextMeasurer) -> f64 {
        let board = match self.board.parts.is_empty() {
            true => 0.0,
            false => self.board.height(w),
        };
        self.states.as_ref().map_or(board, |s| {
            let (_, y, fw) = self.place(w);
            board.max(y + s.fsm.height(fw, m))
        })
    }

    /// 有狀態圖、高度只給 `max_h` 時怎麼放：回（排版的寬, 畫出來縮幾倍），兩個相乘還是 `w`。
    /// 用比較寬的版面排（排得下就並排，矮很多）再整張縮小；`max_h` 是 0 不限。
    pub fn fit(&self, w: f64, max_h: f64, m: &dyn TextMeasurer) -> (f64, f64) {
        let mut s = 1.0;
        while self.states.is_some() && max_h > 0.0 && self.height(w / s, m) * s > max_h {
            if s <= MIN_SCALE {
                break;
            }
            s = f64::max(s - 0.05, MIN_SCALE);
        }
        (w / s, s)
    }

    /// 現在的狀態在整塊圖上從多高到多高：放不下要捲的畫面捲到這裡
    pub fn now_span(&self, w: f64) -> Option<(f64, f64)> {
        let s = self.states.as_ref()?;
        let (_, y, fw) = self.place(w);
        let (a, b) = s.fsm.span(fw, s.now?)?;
        Some((y + a, y + b))
    }

    pub fn hit(&self, w: f64, x: f64, y: f64) -> Option<Hit> {
        if let Some(s) = &self.states {
            let (fx, fy, fw) = self.place(w);
            if let Some(i) = s.fsm.hit(fw, x - fx, y - fy) {
                return Some(Hit::State(i));
            }
        }
        (self.board.hit(w, x, y)).map(|(i, bit)| Hit::Part(i, bit))
    }

    /// 兩張圖：左上角和圖元，照順序疊
    pub fn layers(
        &self,
        w: f64,
        c: &WaveColors,
        m: &dyn TextMeasurer,
    ) -> Vec<((f64, f64), Vec<Prim>)> {
        let mut out = vec![((0.0, 0.0), self.board.prims(w, c, m))];
        if let Some(s) = &self.states {
            let (x, y, fw) = self.place(w);
            let prims = s.fsm.prims(fw, s.now, s.edge, &s.seen, &c.c, m);
            out.push(((x, y), prims));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Kind, Part};
    use crate::fsm::{Edge, State};
    use crate::wiki_chart::EstMeasurer;

    fn bench() -> Bench {
        let state = |n: &str| State {
            name: n.into(),
            note: String::new(),
        };
        Bench {
            board: Board {
                parts: vec![Part {
                    kind: Kind::Switch,
                    name: "go".into(),
                    bits: "0".into(),
                }],
            },
            states: Some(States {
                fsm: Fsm {
                    states: vec![state("停"), state("走")],
                    edges: vec![Edge {
                        from: 0,
                        to: 1,
                        when: "go".into(),
                    }],
                },
                now: Some(0),
                edge: None,
                seen: vec![true, false],
            }),
        }
    }

    // mutation：不縮（手機下面兩個狀態切半）、縮過頭（字看不見）、沒有狀態圖也縮 → 紅
    #[test]
    fn 高度不夠整張縮小_最多到下限() {
        let (s, m) = (bench(), EstMeasurer);
        let full = s.height(600.0, &m);
        assert_eq!(s.fit(600.0, 0.0, &m), (600.0, 1.0));
        assert_eq!(s.fit(600.0, full, &m), (600.0, 1.0));
        let (lw, k) = s.fit(600.0, full * 0.85, &m);
        assert!(k < 1.0 && (lw * k - 600.0).abs() < 1e-9);
        assert!(s.height(lw, &m) * k <= full * 0.85);
        assert_eq!(s.fit(600.0, 10.0, &m).1, MIN_SCALE);
        let only = Bench { states: None, ..s };
        assert_eq!(only.fit(600.0, 10.0, &m), (600.0, 1.0));
    }

    // mutation：hit 不扣左上角 → 寬的時候點狀態點不到；窄的沒往下排 → 高度等於板子
    #[test]
    fn 寬的並排_窄的上下排_點得到開關也點得到狀態() {
        let (s, m) = (bench(), EstMeasurer);
        let alone = s.board.height(800.0);
        let find = |w: f64| {
            let h = s.height(w, &m);
            let mut got = vec![];
            for y in 0..h as usize {
                for x in 0..w as usize {
                    if let Some(Hit::State(i)) = s.hit(w, x as f64, y as f64) {
                        got.push((i, x as f64, y as f64));
                    }
                }
            }
            got
        };
        let wide = find(800.0);
        assert!(wide.iter().all(|p| p.1 >= s.board.width()));
        assert!([0, 1].iter().all(|i| wide.iter().any(|p| p.0 == *i)));
        let narrow = find(300.0);
        assert!(s.height(300.0, &m) > alone + 60.0);
        assert!(narrow.iter().all(|p| p.2 >= alone) && !narrow.is_empty());
        assert_eq!(s.hit(800.0, 40.0, 40.0), Some(Hit::Part(0, Some(0))));

        let only = Bench {
            states: None,
            ..s.clone()
        };
        assert_eq!(only.height(800.0, &m), alone);
        assert_eq!(s.layers(800.0, &crate::chip_theme::WAVE, &m).len(), 2);
    }
}
