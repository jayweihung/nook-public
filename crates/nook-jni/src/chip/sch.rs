//! 電路圖（#1121）：.sch 檔和 Yosys 網表（`netlist.json`）都畫成同一種 `SchView`。
//! 鏡頭、點選在這裡；畫面由 Kotlin 叫 chipSch。圖元跟電腦版同一套（nook-draw 的 sch）。

use nook_core::circuit::Walk;
use nook_core::netlist::{Circuit, Go, Point, Src};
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
    /// 每個元件點了還能往哪去（子模組、切斷的線）；跟 src 一樣
    go: Vec<Option<Go>>,
    /// 走到哪一層；只有網表有
    walk: Option<Walk>,
    /// 這一層整張畫不下時，可以換著往回看的點
    points: Vec<Point>,
    /// 還沒畫過是 None
    cam: Option<Camera>,
    /// 上次照多大的畫面放的
    size: (f64, f64),
    /// 按過「全部」：畫面大小變了照樣放整張
    whole: bool,
    /// 兩指縮放的中心
    focus: (f64, f64),
    pub(super) net: Option<usize>,
    pub(super) pick: Option<usize>,
}

pub(super) fn open(path: &Path) -> Result<Schem, String> {
    let (o, walk) = ds::open(path)?;
    Ok(Schem {
        shapes: o.shapes,
        view: o.view,
        src: o.src,
        go: o.go,
        points: walk.as_ref().map(Walk::points).unwrap_or_default(),
        walk,
        cam: None,
        size: (0.0, 0.0),
        whole: false,
        focus: (0.0, 0.0),
        net: None,
        pick: None,
    })
}

impl Schem {
    /// 換一張（進子模組、換一個點往回看、回上一層）
    fn show(&mut self, c: Circuit) {
        let o = ds::Opened::from(c);
        self.points = self.walk.as_ref().map(Walk::points).unwrap_or_default();
        (self.shapes, self.view, self.src, self.go) = (o.shapes, o.view, o.src, o.go);
        (self.net, self.pick) = (None, None);
        // 下次畫的時候照那時的大小放
        (self.cam, self.whole) = (None, false);
    }

    /// 走一步：`sch-go` 點著的那塊走進去、`sch-crumb` a=第幾站、`sch-from` a=第幾個點往回看。
    /// 畫不出來就留在原地，回原因；不是這三個回 None
    pub(super) fn walk(&mut self, what: &str, a: f64) -> Option<Result<(), String>> {
        let i = a as usize;
        let w = self.walk.as_mut();
        let got = match what {
            "sch-go" => {
                let i = self.pick.unwrap_or(usize::MAX);
                let go = self.go.get(i).and_then(Option::as_ref);
                go.zip(w)
                    .map(|(g, w)| w.go(g, &self.view.instances[i].name))
            }
            "sch-crumb" => w.and_then(|w| w.jump(i)).map(Ok),
            "sch-from" => self.points.get(i).zip(w).map(|(p, w)| w.pick(&p.key)),
            _ => return None,
        };
        Some(got.map_or(Ok(()), |c| c.map(|c| self.show(c))))
    }

    /// 可以往回看的點（`sch-points` 才給：一層可能有幾千個）
    pub(super) fn points(&self) -> Value {
        (self.points.iter())
            .map(|p| json!({ "label": p.label, "register": p.register }))
            .collect()
    }

    /// 給 Natasha 的：走到哪一層、元件、接線、點著的
    pub(super) fn tell(&self, max: usize) -> String {
        let at = self.walk.as_ref().and_then(Walk::tell).unwrap_or_default();
        let max = max.saturating_sub(at.chars().count());
        at + &chip_text::schematic(&self.view, self.net, self.pick, max)
    }

    /// 給 Kotlin 的：下面那行字、「問 Natasha」問的那句（沒點東西是 null）、點到的元件在原始碼哪裡（`design`、`file`、`line` 直接給 chipOpenAt）。
    /// 沒有 `ex` 的是我的晶片：他取的名字不送給她，不給問（同電腦版）
    pub(super) fn json(&self, v: &mut Value, ex: Option<&Example>) {
        v["info"] = self.view.info(self.net, self.pick).into();
        v["ask"] = (ex.and_then(|_| self.view.ask(self.net, self.pick))).into();
        let go = self.pick.and_then(|i| self.go.get(i)?.as_ref());
        v["go"] = go.map(Go::say).into();
        if let Some(w) = &self.walk {
            (v["crumbs"], v["layer"]) = (json!(w.crumbs()), w.note().into());
            v["points"] = self.points.len().into();
        }
        let at = self.pick.and_then(|i| self.src.get(i)?.as_ref());
        // 沒收進範例的檔（別的資料夾的 .h）打不開：不給按，寫在哪一行照樣在 info 裡
        if let Some((s, e)) = at
            .zip(ex)
            .filter(|(s, e)| e.file_of(&e.id, &s.file).is_some())
        {
            v["src"] = json!({ "design": e.id, "file": s.file, "line": s.line });
        }
    }

    /// `zoom-at` a=x、b=y 記中心 → `zoom` a=倍率（>1 拉近）；`pan` a=dx、b=dy；`full` 整張；
    /// `tap` a=x、b=y：先看導線、再看元件，點空白取消。走進去、回上一層見 [`Self::walk`]
    pub(super) fn act(&mut self, what: &str, a: f64, b: f64) {
        if !(a.is_finite() && b.is_finite()) {
            return;
        }
        match what {
            "zoom-at" => self.focus = (a, b),
            // 下次畫的時候照那時的大小放整張
            "full" => (self.cam, self.whole) = (None, true),
            _ => {
                let Some(cam) = &mut self.cam else { return };
                match what {
                    "zoom" if a > 0.0 => {
                        self.view.zoom(cam, a, self.focus, self.size);
                    }
                    "pan" => {
                        cam.pan(a, b);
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

    /// 畫進 w×h（CSS 像素）的圖元；第一次、或沒動過鏡頭而大小變了就重放
    fn prims(&mut self, w: f64, h: f64) -> Vec<Prim> {
        let was = std::mem::replace(&mut self.size, (w, h));
        let b = self.view.bounds;
        let new = ds::refit(&self.shapes, b, self.whole, self.cam, was, self.size);
        self.cam = new.or(self.cam);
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
        let ex: Example = serde_json::from_value(json!({
            "id": "inv", "title": "反相器", "files": [{ "name": "inv.sv" }]
        }))
        .unwrap();
        let say = |s: &Schem| {
            let mut v = json!({});
            s.json(&mut v, Some(&ex));
            v
        };
        assert_eq!(say(&s)["info"], "1 個元件");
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
        // 範例沒收那個檔：不給按，在哪一行照樣寫著
        let mut none = json!({});
        s.json(&mut none, Some(&Example::default()));
        assert!(none.get("src").is_none(), "{none}");
        assert!(
            none["info"].as_str().unwrap().contains("inv.sv:4"),
            "{none}"
        );
        // 點導線：選網路、元件取消
        let w = s.view.nets[0].wires[0];
        let (x, y) = fit.to_screen((w[0] + w[2]) / 2.0, (w[1] + w[3]) / 2.0);
        s.act("tap", x, y);
        let v = say(&s);
        assert!(v["info"].as_str().unwrap().starts_with("網路 "), "{v}");
        assert!(v.get("src").is_none());
        assert!(v["ask"].as_str().unwrap().contains("這條線"), "{v}");
        // 我的晶片（沒有範例）：他取的名字不拿去問她
        let mut own = json!({});
        s.json(&mut own, None);
        assert_eq!(own["info"], v["info"]);
        assert!(own["ask"].is_null(), "{own}");
        s.act("tap", -500.0, -500.0);
        assert_eq!(say(&s)["info"], "1 個元件");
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
        s.prims(700.0, 500.0);
        assert_ne!(s.cam.unwrap(), zoomed);
        s.act("pan", f64::NAN, 0.0);
        assert!(s.cam.unwrap().ox.is_finite());
    }

    // mutation：「全部」當成自己拖過、還沒畫就按放出 0 倍、拖過的也重放 → 紅
    #[test]
    fn 按過全部_折疊開合還是整張() {
        let dir = std::env::temp_dir().join(format!("nook-sch-full-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(eda::NETLIST);
        std::fs::write(&path, NOT).unwrap();
        let (wide, thin) = ((840.0, 700.0), (460.0, 360.0));
        for early in [false, true] {
            let mut s = open(&path).unwrap();
            let whole = |s: &Schem, (w, h)| Some(Camera::fit(s.view.bounds.unwrap(), w, h));
            if !early {
                s.prims(wide.0, wide.1);
            }
            s.act("full", 0.0, 0.0);
            for size in [wide, thin, wide] {
                s.prims(size.0, size.1);
                assert_eq!(s.cam, whole(&s, size));
            }
            // 自己拖過的不動；再按一次「全部」又跟著走
            s.act("pan", 30.0, 0.0);
            let mine = s.cam;
            s.prims(thin.0, thin.1);
            assert_eq!(s.cam, mine);
            s.act("full", 0.0, 0.0);
            s.prims(wide.0, wide.1);
            assert_eq!(s.cam, whole(&s, wide));
        }
        std::fs::remove_dir_all(&dir).unwrap();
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
