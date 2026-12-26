//! 電路圖（#1121）：.sch 檔和 Yosys 網表（`netlist.json`）都畫成同一種 `SchView`。
//! 鏡頭、點選在這裡；畫面由 Kotlin 叫 chipSch。圖元跟電腦版同一套（nook-draw 的 sch）。

use nook_core::netlist::{self, Src};
use nook_core::sch::Camera;
use nook_draw::sch as ds;

use super::*;

/// 手指點多近算點到導線（dp）
const NEAR: f64 = 8.0;

pub(super) struct Schem {
    /// 圖元搬到 `shapes` 了，這裡的 shapes 是空的
    pub(super) view: SchView,
    shapes: Vec<ds::Shape>,
    /// 跟 `view.instances` 一一對應；.sch 檔是空的
    src: Vec<Option<Src>>,
    /// 還沒畫過是 None
    cam: Option<Camera>,
    /// 上次照多大的畫面放的
    size: (f64, f64),
    /// 縮放、拖過了：畫面大小變了不重放
    moved: bool,
    /// 兩指縮放的中心
    focus: (f64, f64),
    pub(super) net: Option<usize>,
    pub(super) pick: Option<usize>,
}

/// 讀 .sch 或網表；錯誤是給人看的一句話
pub(super) fn open(path: &Path) -> Result<Schem, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let (mut view, src) = if name == eda::NETLIST {
        let raw = std::fs::read_to_string(path).map_err(|e| format!("{name}：讀不了（{e}）"))?;
        let c = netlist::parse(&raw)?;
        (c.view, c.src)
    } else {
        let v = SchView::open(path).map_err(|e| format!("{name}：{e}"))?;
        (v, vec![])
    };
    let shapes = std::mem::take(&mut view.shapes);
    Ok(Schem {
        shapes: shapes.into_iter().filter_map(ds::from_core).collect(),
        view,
        src,
        cam: None,
        size: (0.0, 0.0),
        moved: false,
        focus: (0.0, 0.0),
        net: None,
        pick: None,
    })
}

impl Schem {
    fn fit(&mut self) {
        let (w, h) = self.size;
        self.cam = self.view.bounds.map(|b| Camera::fit(b, w, h));
        self.moved = false;
    }

    /// 給 Kotlin 的：下面那行字、「問 Natasha」問的那句（沒點東西是 null）、點到的元件在原始碼哪裡（`design`、`file`、`line` 直接給 chipOpenAt）
    pub(super) fn json(&self, v: &mut Value, ex: Option<&Example>) {
        v["info"] = self.view.info(self.net, self.pick).into();
        v["ask"] = self.view.ask(self.net, self.pick).into();
        let at = self.pick.and_then(|i| self.src.get(i)?.as_ref());
        if let Some((s, e)) = at.zip(ex) {
            v["src"] = json!({ "design": e.seen_name(), "file": s.file, "line": s.line });
        }
    }

    /// `zoom-at` a=x、b=y 記中心 → `zoom` a=倍率（>1 拉近）；`pan` a=dx、b=dy；`full` 整張；
    /// `tap` a=x、b=y：先看導線、再看元件，點空白取消
    pub(super) fn act(&mut self, what: &str, a: f64, b: f64) {
        if !(a.is_finite() && b.is_finite()) {
            return;
        }
        match what {
            "zoom-at" => self.focus = (a, b),
            "full" => self.fit(),
            _ => {
                let Some(cam) = &mut self.cam else { return };
                match what {
                    "zoom" if a > 0.0 => {
                        cam.zoom_at(a, self.focus.0, self.focus.1);
                        self.moved = true;
                    }
                    "pan" => {
                        cam.pan(a, b);
                        self.moved = true;
                    }
                    "tap" => {
                        let (x, y) = cam.to_world(a, b);
                        self.net = self.view.net_at(x, y, NEAR / cam.scale);
                        let hit = (self.net.is_none())
                            .then(|| self.view.instance_at(x, y))
                            .flatten();
                        self.pick = hit.and_then(|h| {
                            (self.view.instances.iter()).position(|i| std::ptr::eq(i, h))
                        });
                    }
                    _ => {}
                }
            }
        }
    }

    /// 畫進 w×h（CSS 像素）的圖元；第一次、或沒動過鏡頭而大小變了就整張放進去
    fn prims(&mut self, w: f64, h: f64) -> Vec<Prim> {
        if self.cam.is_none() || !self.moved && self.size != (w, h) {
            self.size = (w, h);
            self.fit();
        }
        self.size = (w, h);
        let Some(c) = self.cam else { return vec![] };
        let cam = ds::Camera {
            scale: c.scale,
            ox: c.ox,
            oy: c.oy,
        };
        let sel = (self.pick.and_then(|i| self.view.instances.get(i)))
            .map(|i| (i.bbox.x1, i.bbox.y1, i.bbox.x2, i.bbox.y2));
        // 選的網路換成 shapes 裡那幾條導線的索引
        let net: Vec<usize> = (self.net.and_then(|n| self.view.nets.get(n)))
            .map(|n| {
                (self.shapes.iter().enumerate())
                    .filter(|(_, s)| {
                        matches!(s, ds::Shape::Wire { x1, y1, x2, y2, .. }
                            if n.wires.contains(&[*x1, *y1, *x2, *y2]))
                    })
                    .map(|(i, _)| i)
                    .collect()
            })
            .unwrap_or_default();
        let mut out = ds::prims(&self.shapes, &cam, w, h, &chip_theme::SCH, sel);
        let hi = ds::net_prims(&self.shapes, &net, &cam, w, h, chip_theme::COLORS.accent);
        out.extend(hi);
        out
    }
}

/// 電路圖畫進 w×h（CSS 像素），dpr 倍出 PNG；沒開電路圖是 None（不要在 UI 執行緒叫）
pub fn sch_png(w: f64, h: f64, dpr: f64) -> Option<Vec<u8>> {
    if !(w >= 1.0 && h >= 1.0 && dpr > 0.0) {
        return None;
    }
    let prims = match lock(&STATE).doc.as_mut().map(|d| &mut d.body) {
        Some(Body::Sch(s)) => s.prims(w, h),
        _ => return None,
    };
    png(w, h, dpr, &prims)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOT: &str = r#"{"modules":{"m":{"ports":{
      "a":{"direction":"input","bits":[2]},"y":{"direction":"output","bits":[3]}},
      "cells":{"n":{"type":"$not","port_directions":{"A":"input","Y":"output"},
        "connections":{"A":[2],"Y":[3]},"attributes":{"src":"/work/inv.sv:4.1-4.9"}}}}}}"#;

    #[test]
    fn 網表打開_畫圖_點元件和導線_縮放() {
        let dir = std::env::temp_dir().join(format!("nook-sch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(eda::NETLIST);
        std::fs::write(&path, NOT).unwrap();
        assert_eq!(kind_of(eda::NETLIST), "sch");
        let mut s = open(&path).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!s.prims(360.0, 240.0).is_empty());
        let fit = s.cam.unwrap();
        let ex = Example {
            design: Some("inv".into()),
            ..Default::default()
        };
        let say = |s: &Schem| {
            let mut v = json!({});
            s.json(&mut v, Some(&ex));
            v
        };
        assert_eq!(say(&s)["info"], "3 個元件");
        // 點 NOT 本體：有原始碼位置
        let i = (s.view.instances.iter())
            .position(|i| i.symbol == "$not")
            .unwrap();
        let b = s.view.instances[i].bbox;
        let (x, y) = fit.to_screen((b.x1 + b.x2) / 2.0, b.y1 + 1.0);
        s.act("tap", x, y);
        let v = say(&s);
        assert_eq!(
            v["src"],
            json!({ "design": "inv", "file": "inv.sv", "line": 4 })
        );
        assert!(v["ask"].as_str().unwrap().contains("（inv.sv:4）"), "{v}");
        // 點導線：選網路、元件取消
        let w = s.view.nets[0].wires[0];
        let (x, y) = fit.to_screen((w[0] + w[2]) / 2.0, (w[1] + w[3]) / 2.0);
        s.act("tap", x, y);
        let v = say(&s);
        assert!(v["info"].as_str().unwrap().starts_with("網路 "), "{v}");
        assert!(v.get("src").is_none());
        assert!(v["ask"].as_str().unwrap().contains("這條線"), "{v}");
        s.act("tap", -500.0, -500.0);
        assert_eq!(say(&s)["info"], "3 個元件");
        assert!(say(&s)["ask"].is_null());
        // 兩指放大後畫面變大不重放；full 放回整張
        s.act("zoom-at", 100.0, 80.0);
        s.act("zoom", 2.0, 0.0);
        let zoomed = s.cam.unwrap();
        assert_eq!(zoomed.scale, fit.scale * 2.0);
        assert_eq!(zoomed.to_world(100.0, 80.0), fit.to_world(100.0, 80.0));
        s.prims(700.0, 500.0);
        assert_eq!(s.cam.unwrap(), zoomed);
        s.act("full", 0.0, 0.0);
        assert_ne!(s.cam.unwrap(), zoomed);
        s.act("pan", f64::NAN, 0.0);
        assert!(s.cam.unwrap().ox.is_finite());
    }

    // mutation：put 不拿回收著的那張 → 返回時又縮回整張；關掉時沒丟 → 下次打開是放大的
    #[test]
    fn 從電路圖去看程式_返回時放大和點選都還在() {
        let _g = crate::test_global();
        forget();
        let dir = std::env::temp_dir().join(format!("nook-sch-back-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(eda::NETLIST);
        std::fs::write(&path, NOT).unwrap();
        let show = |p: &Path, body| {
            let ex = Example {
                id: "inv".into(),
                ..Default::default()
            };
            put(ex, p.into(), Ok(body), ROUND.load(Ordering::SeqCst));
        };
        let circuit = || Body::Sch(Box::new(open(&path).unwrap()));
        let state = || match &lock(&STATE).doc {
            Some(Doc {
                body: Body::Sch(s), ..
            }) => (s.cam.map(|c| c.scale), s.pick),
            _ => panic!("不是電路圖"),
        };
        show(&path, circuit());
        if let Some(Doc {
            body: Body::Sch(s), ..
        }) = &mut lock(&STATE).doc
        {
            s.prims(360.0, 240.0);
            s.act("zoom", 2.0, 0.0);
            s.pick = Some(0);
        }
        let was = state();
        assert!(was.0.is_some());
        show(&dir.join("inv.sv"), Body::Src(colored("module inv;")));
        show(&path, circuit());
        assert_eq!(state(), was);
        // 關掉再開是整張
        act("close", 0.0, 0.0);
        show(&path, circuit());
        assert_eq!(state(), (None, None));
        forget();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
