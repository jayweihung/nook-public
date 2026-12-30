//! 合成的電路圖一層一層看（#1462，電腦、手機共用）：走到哪一層、從哪個點往回看、怎麼回來。
//! 畫不下的層（超過 [`netlist::MAX_CELLS`] 塊）不給空白：先從第一個輸出往回畫一段，別的輸出、暫存器在清單裡挑。
use crate::netlist::{Circuit, Design, Go, Module, Point, MAX_CELLS};

/// 走到的一站
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    module: String,
    /// 往回看的那條線（[`Point::key`]、[`Go::Back`]）和它的名字；整層都畫的是 None
    from: Option<(String, String)>,
}

pub struct Walk {
    design: Design,
    /// 最後一個是現在看的；不會是空的
    trail: Vec<Place>,
}

impl Walk {
    pub fn read(json: &str) -> Result<(Walk, Circuit), String> {
        let design = Design::read(json)?;
        let top = design.top().to_owned();
        let mut w = Walk {
            design,
            trail: vec![],
        };
        let (at, c) = w.look(&top)?;
        w.trail.push(at);
        Ok((w, c))
    }

    /// 這個模組先看什麼：畫得下就整層，畫不下從第一個輸出往回（沒有輸出就第一個暫存器）
    fn look(&self, module: &str) -> Result<(Place, Circuit), String> {
        let place = |from| Place {
            module: module.to_owned(),
            from,
        };
        if self.info(module).is_none_or(|m| m.items <= MAX_CELLS) {
            return Ok((place(None), self.design.draw(module)?));
        }
        let mut why = String::from("這一層的元件太多，也沒有輸出可以往回看");
        for p in self.design.points(module)? {
            // 有的輸出直接接輸入、沒有元件：換下一個
            match self.design.cone(module, &p.key) {
                Ok(c) => return Ok((place(Some((p.key, p.label))), c)),
                Err(e) => why = e,
            }
        }
        Err(why)
    }

    fn info(&self, module: &str) -> Option<Module> {
        (self.design.modules().into_iter()).find(|m| m.name == module)
    }

    fn at(&self) -> &Place {
        self.trail.last().expect("至少有一站")
    }

    /// 點了一塊往下走；`label` 是那一塊畫面上的名字。畫不出來就留在原地，回為什麼
    pub fn go(&mut self, go: &Go, label: &str) -> Result<Circuit, String> {
        let (place, c) = match go {
            Go::Module(m) => self.look(m)?,
            Go::Back(key) => self.back_from(key, label)?,
        };
        self.trail.push(place);
        Ok(c)
    }

    fn back_from(&self, key: &str, label: &str) -> Result<(Place, Circuit), String> {
        let module = self.at().module.clone();
        let c = self.design.cone(&module, key)?;
        let from = Some((key.to_owned(), label.to_owned()));
        Ok((Place { module, from }, c))
    }

    /// 換一個點往回看：留在同一層，不多一站
    pub fn pick(&mut self, key: &str) -> Result<Circuit, String> {
        let points = self.points();
        let p = (points.iter().find(|p| p.key == key)).ok_or("找不到這個點")?;
        let (place, c) = self.back_from(key, &p.label)?;
        *self.trail.last_mut().expect("至少有一站") = place;
        Ok(c)
    }

    /// 回到第 `i` 站（[`Walk::crumbs`] 的索引）；已經在那裡或沒有這一站是 None
    pub fn jump(&mut self, i: usize) -> Option<Circuit> {
        if i + 1 >= self.trail.len() {
            return None;
        }
        let p = &self.trail[i];
        // 走過的都畫得出來
        let c = match &p.from {
            Some((key, _)) => self.design.cone(&p.module, key),
            None => self.design.draw(&p.module),
        };
        let c = c.ok()?;
        self.trail.truncate(i + 1);
        Some(c)
    }

    /// 上面那排路徑：每一站的名字，最後一個是現在這站
    pub fn crumbs(&self) -> Vec<String> {
        let mut last = "";
        (self.trail.iter())
            .map(|p| {
                let same = std::mem::replace(&mut last, &p.module) == p.module;
                match &p.from {
                    // 同一層再往回：只寫線的名字
                    Some((_, l)) if same => l.clone(),
                    _ => (self.info(&p.module)).map_or_else(|| p.module.clone(), |m| m.title),
                }
            })
            .collect()
    }

    /// 這一層整張畫不下時的說明；畫得下是 None
    pub fn note(&self) -> Option<String> {
        let p = self.at();
        let (_, label) = p.from.as_ref()?;
        let n = self.info(&p.module)?.items;
        Some(format!(
            "這一層有 {n} 個元件和接腳，一張畫不下。這裡是「{label}」從哪裡算出來的，往回畫到暫存器或輸入為止"
        ))
    }

    /// 給 Natasha：走到哪一層、這張是不是只有一段。只有一層、整張都在的不用說
    pub fn tell(&self) -> Option<String> {
        let at =
            (self.trail.len() > 1).then(|| format!("他看的這一層：{}", self.crumbs().join(" › ")));
        let v: Vec<_> = at.into_iter().chain(self.note()).collect();
        (!v.is_empty()).then(|| v.join("\n") + "\n")
    }

    /// 可以換著看的點：畫不下的層才給
    pub fn points(&self) -> Vec<Point> {
        let p = self.at();
        if p.from.is_none() {
            return vec![];
        }
        let mut v = self.design.points(&p.module).unwrap_or_default();
        v.sort_by_cached_key(|p| (p.register, by_number(&p.label)));
        v
    }

    /// 現在從哪個點往回看（[`Point::key`]）
    pub fn from(&self) -> Option<&str> {
        Some(&self.at().from.as_ref()?.0)
    }
}

/// 照數字大小排：r2 在 r10 前面
fn by_number(s: &str) -> Vec<(String, u64)> {
    let mut v = vec![(String::new(), 0u64)];
    let mut digits = false;
    for c in s.chars() {
        match c.to_digit(10) {
            Some(d) => {
                let n = &mut v.last_mut().expect("至少一段").1;
                *n = n.saturating_mul(10).saturating_add(d.into());
            }
            None => {
                if digits {
                    v.push((String::new(), 0));
                }
                v.last_mut().expect("至少一段").0.push(c);
            }
        }
        digits = c.is_ascii_digit();
    }
    v
}

impl Go {
    /// 點了那一塊之後鈕上的字
    pub fn say(&self) -> &'static str {
        match self {
            Go::Module(_) => "進去看",
            Go::Back(_) => "再往回看",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// top：一顆 cpu 加一個 NOT；cpu 是 `n` 個 NOT 串起來、最後進一顆暫存器
    fn design(n: u64) -> String {
        let not = |a: u64, y: u64| {
            json!({"type": "$not", "port_directions": {"A": "input", "Y": "output"},
                   "connections": {"A": [a], "Y": [y]}})
        };
        let mut cells = serde_json::Map::new();
        for i in 0..n {
            cells.insert(format!("n{i}"), not(10 + i, 11 + i));
        }
        cells.insert(
            "r".into(),
            json!({"type": "$dff", "port_directions": {"CLK": "input", "D": "input", "Q": "output"},
                   "connections": {"CLK": [2], "D": [10 + n], "Q": [3]}}),
        );
        json!({"modules": {
            "top": {"attributes": {"top": "1"},
                "ports": {"clk": {"direction": "input", "bits": [2]}, "a": {"direction": "input", "bits": [5]},
                          "y": {"direction": "output", "bits": [7]}},
                "cells": {
                    "u": {"type": "cpu", "port_directions": {"clk": "input", "d": "input", "q": "output"},
                          "connections": {"clk": [2], "d": [5], "q": [6]}},
                    "inv": not(6, 7)}},
            "cpu": {"ports": {"clk": {"direction": "input", "bits": [2]}, "d": {"direction": "input", "bits": [10]},
                              "q": {"direction": "output", "bits": [3]}},
                "cells": cells}
        }})
        .to_string()
    }

    fn go_of(c: &Circuit) -> (Go, String) {
        let i = c.go.iter().position(Option::is_some).expect("有地方去");
        (c.go[i].clone().unwrap(), c.view.instances[i].name.clone())
    }

    #[test]
    fn 點子模組進去_路徑點回來() {
        let (mut w, c) = Walk::read(&design(3)).unwrap();
        assert_eq!((w.crumbs(), w.note()), (vec!["top".to_owned()], None));
        assert_eq!(w.tell(), None);
        assert!(w.points().is_empty() && w.jump(0).is_none(), "已經在那裡");
        let (go, label) = go_of(&c);
        assert_eq!((&go, go.say()), (&Go::Module("cpu".into()), "進去看"));
        let inner = w.go(&go, &label).unwrap();
        assert_eq!(w.crumbs(), ["top", "cpu"]);
        assert_eq!(w.tell().unwrap(), "他看的這一層：top › cpu\n");
        assert_ne!(inner.view, c.view);
        assert_eq!(w.jump(0).unwrap().view, c.view);
        assert_eq!(w.crumbs(), ["top"]);
        // 不在裡面的名字：留在原地
        assert!(w.go(&Go::Module("沒有".into()), "").is_err());
        assert!(w.pick("n999").is_err() && w.jump(9).is_none());
        assert_eq!(w.crumbs(), ["top"]);
    }

    #[test]
    fn 名字照數字大小排() {
        let mut v = ["r10", "r2", "a[12]", "a[3]", "r", "2b"];
        v.sort_by_cached_key(|s| by_number(s));
        assert_eq!(v, ["2b", "a[3]", "a[12]", "r", "r2", "r10"]);
    }

    #[test]
    fn 畫不下的層先給一段_挑別的點留在同一層_再往回多一站() {
        let (mut w, c) = Walk::read(&design(5000)).unwrap();
        let (go, label) = go_of(&c);
        let c = w.go(&go, &label).unwrap();
        assert!(c.view.instances.len() > 10, "不是空白");
        assert!(w.note().unwrap().contains("5004 個元件"), "{:?}", w.note());
        let p = w.points();
        assert_eq!(w.from(), Some(p[0].key.as_str()));
        w.pick(&p.last().unwrap().key).unwrap();
        assert_eq!(w.crumbs(), ["top", "cpu"]);
        let (go, label) = go_of(&c);
        assert_eq!(go.say(), "再往回看");
        w.go(&go, &label).unwrap();
        assert_eq!(w.crumbs(), ["top", "cpu", &label]);
        assert_eq!(w.jump(1).unwrap().view, c.view);
    }
}
