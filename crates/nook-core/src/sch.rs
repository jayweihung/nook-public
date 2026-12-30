//! 晶片設計工具 7e「電路圖檢視」的讀取層（#680）：讀 xschem 的 .sch／.sym（文字檔），把元件符號照位置、旋轉、鏡像
//! 展開成導線、線段、方框、圓弧、多邊形、文字，畫面（nook-draw）照 `SchView` 直接畫；只看不改。
//! 格式照 xschem 手冊 developer_info 的 file format 一節（檔案版本 1.3）；座標 y 往下（跟 X11 一樣）。
//! 檔案是外來的：壞檔、超量一律回錯誤，不 panic。

use std::collections::HashMap;
use std::rc::Rc;

/// 單一檔（.sch 或一個 .sym）的大小上限
pub const MAX_FILE: usize = 20 << 20;
/// 元件上限（符號裡再放的元件也算）
pub const MAX_INSTANCES: usize = 100_000;
/// 符號裡再放符號的層數上限
pub const MAX_DEPTH: usize = 8;
/// 展開後的圖元上限：10 萬個元件各套一個大符號會把記憶體吃光
pub const MAX_SHAPES: usize = 4_000_000;
/// 展開後多邊形的總點數上限：MAX_SHAPES 只數個數，一個 200 萬點的 P 擺 10 萬次也只算 10 萬個
pub const MAX_POINTS: usize = 4_000_000;
/// 展開後文字的總位元組上限（含 @屬性 代換後的長度）；要放得下一個塞滿文字的 MAX_FILE 檔
pub const MAX_TEXT: usize = 32 << 20;

/// xschem 預設的圖層號碼（顏色由畫面決定）
pub const WIRE_LAYER: u8 = 1;
pub const TEXT_LAYER: u8 = 3;
pub const SYM_LAYER: u8 = 4;
pub const PIN_LAYER: u8 = 5;
/// 網表的埠名：少了它輸入輸出只剩空框，縮小時也要看得到（nook-draw 有同一個數字）
pub const NAME_LAYER: u8 = 250;

/// 縮放倍率的範圍（螢幕像素／圖上一單位）
pub const MIN_SCALE: f64 = 1e-4;
pub const MAX_SCALE: f64 = 1e3;

/// 填色：`fill=false`、`fill=true`（xschem 畫斜線網點）、`fill=full`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fill {
    None,
    Pattern,
    Full,
}

/// 畫面要畫的圖元，都已經是整張圖的座標
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    /// 導線（N，圖層 1）；`label` 是 `lab=` 的網路名，沒寫就是 None
    Wire {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        label: Option<String>,
    },
    Line {
        layer: u8,
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
    },
    /// x1 ≤ x2、y1 ≤ y2
    Rect {
        layer: u8,
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        fill: Fill,
    },
    /// 角度用度；`start` 從 3 點鐘方向逆時針（畫面上看）量、在 [0,360)，`sweep` 從 start 再逆時針，360 是整圈
    Arc {
        layer: u8,
        cx: f64,
        cy: f64,
        r: f64,
        start: f64,
        sweep: f64,
        fill: Fill,
    },
    /// 收合的多邊形最後一點等於第一點
    Poly {
        layer: u8,
        pts: Vec<(f64, f64)>,
        fill: Fill,
    },
    /// `rot` 0–3、`flip` 決定字框的哪個角落在 (x, y)（同 xschem）；`xscale`、`yscale` 是 xschem 的字大小倍率
    Text {
        layer: u8,
        x: f64,
        y: f64,
        rot: u8,
        flip: bool,
        xscale: f64,
        yscale: f64,
        hcenter: bool,
        vcenter: bool,
        text: String,
    },
}

/// 元件的腳位（符號裡圖層 5 的方框中心），整張圖的座標
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pin {
    pub name: String,
    pub x: f64,
    pub y: f64,
    /// 網表：寫在腳邊的字。沒有網路時是接死的常數（8'hB8），有網路時是只取它的哪幾位（[7:1]）
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
}

/// 圖上一個元件（最上層的；符號裡再放的只畫、不列）
#[derive(Debug, Clone, PartialEq)]
pub struct Instance {
    /// `name=`，例如 M1、R3
    pub name: String,
    /// 符號檔名，例如 `sky130_fd_pr/nfet_01v8.sym`
    pub symbol: String,
    /// 滑鼠停留時看的主要參數（value、W、L…），照檔案寫的
    pub params: Vec<(String, String)>,
    /// 這個元件畫出來的範圍（滑鼠停留判斷用）
    pub bbox: Bounds,
    pub pins: Vec<Pin>,
    /// `lab=`：標籤類元件（lab_pin、ipin、opin、vdd、gnd…）的網路名
    pub label: Option<String>,
}

/// 一個網路：連在一起的導線和接腳（連法照 xschem：導線端點相接、端點落在別條導線上、接腳在導線上、
/// 接腳碰接腳；同名標籤元件算同一網）
#[derive(Debug, Clone, PartialEq)]
pub struct Net {
    /// 標籤元件的 `lab=`；沒有就用導線的 `lab=`（xschem 存檔時自動取的 #net1 之類）
    pub name: Option<String>,
    /// 這個網路的導線（整張圖座標 x1, y1, x2, y2），點選後畫高亮用
    pub wires: Vec<[f64; 4]>,
    /// 接到的接腳：(instances 的索引, 那個元件 pins 的索引)，標籤元件自己的接腳也在裡面
    pub pins: Vec<(usize, usize)>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SchView {
    pub shapes: Vec<Shape>,
    pub instances: Vec<Instance>,
    /// 全圖範圍；空圖是 None
    pub bounds: Option<Bounds>,
    /// 最上層導線和元件接腳連成的網路（有導線、或兩個以上接腳相碰的才算）
    pub nets: Vec<Net>,
    /// 作者直接寫在圖上的字（元件自己帶的不算）
    pub notes: Vec<String>,
    /// 尺寸這類參數沒另外給時用多少（`WP` 是 `45u`）
    pub defaults: Vec<(String, String)>,
}

/// 縮放平移：螢幕 = 圖 × scale + (ox, oy)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub scale: f64,
    pub ox: f64,
    pub oy: f64,
}

/// 合成網表畫出來的輸入輸出腳
pub const PORT: &str = "port";

/// 網表的元件寫在原始碼哪裡（`params` 的一項，值是「檔名:行」）
pub const SRC_KEY: &str = "原始碼";

const PARAM_KEYS: [&str; 7] = ["value", "W", "L", "w", "l", "nf", "model"];

impl SchView {
    /// 讀 .sch 文字；`resolve_symbol` 給符號名（C 記錄裡寫的）回 .sym 文字，找不到回 None（畫成標名字的方框）
    pub fn parse(
        text: &str,
        mut resolve_symbol: impl FnMut(&str) -> Option<String>,
    ) -> Result<SchView, String> {
        let top = parse_file(text, false)?;
        let mut cx = Ctx {
            resolve: &mut resolve_symbol,
            cache: HashMap::new(),
            n_inst: 0,
            n_pts: 0,
            n_text: 0,
            out: Vec::new(),
        };
        cx.shapes(&top, &Xf::ID, None)?;
        // 最上層的導線都在這之前（元件展開的圖元接在後面，標題框刪的也只在後面）
        let top_end = cx.out.len();
        let mut instances = Vec::with_capacity(top.insts.len());
        // 標題框（title.sym 之類）又長又在角落，算進全圖範圍會把電路縮成一小塊：fit 時略過它畫出的圖元
        let mut skip: Vec<(usize, usize)> = vec![];
        for i in &top.insts {
            let from = cx.out.len();
            let (sym, t) = cx.place(i, &Xf::ID, 1)?;
            if is_title(&i.sym) {
                skip.push((from, cx.out.len()));
            }
            let bbox = Bounds::of(&cx.out[from..]).unwrap_or(Bounds {
                x1: i.x,
                y1: i.y,
                x2: i.x,
                y2: i.y,
            });
            let pins = sym
                .pins
                .iter()
                .map(|p| {
                    let (x, y) = t.pt(p.x, p.y);
                    Pin {
                        name: p.name.clone(),
                        x,
                        y,
                        note: None,
                    }
                })
                .collect();
            let params = PARAM_KEYS
                .iter()
                .filter_map(|k| get(&i.attrs, k).map(|v| (k.to_string(), v.to_string())))
                .collect();
            instances.push(Instance {
                name: get(&i.attrs, "name").unwrap_or_default().to_string(),
                symbol: i.sym.clone(),
                params,
                bbox,
                pins,
                label: get(&i.attrs, "lab").map(str::to_string),
            });
        }
        let bounds = {
            let (mut b, mut words) = (None, None);
            let mut at = 0;
            for (from, to) in skip.iter().copied().chain([(cx.out.len(), cx.out.len())]) {
                if let Some(r) = Bounds::of(&cx.out[at..from]) {
                    Bounds::add(&mut b, r.x1, r.y1);
                    Bounds::add(&mut b, r.x2, r.y2);
                }
                (cx.out[at..from].iter()).for_each(|s| add_words(&mut words, s));
                at = to;
            }
            // 字最多讓四邊各多一成：腳位名字看得到就好，整段的模擬指令、亂寫的大字不會把電路擠成一小塊
            if let (Some(n), Some(w)) = (b.as_mut(), words) {
                let more = (n.x2 - n.x1).max(n.y2 - n.y1) * 0.1;
                n.x1 = n.x1.min(w.x1.max(n.x1 - more));
                n.y1 = n.y1.min(w.y1.max(n.y1 - more));
                n.x2 = n.x2.max(w.x2.min(n.x2 + more));
                n.y2 = n.y2.max(w.y2.min(n.y2 + more));
            }
            // 整張都是標題框時還是要有範圍（也不刪，不然什麼都不剩）
            b.or_else(|| {
                skip.clear();
                Bounds::of(&cx.out)
            })
        };
        // 標題框不畫：fit 略過它，畫出來會被裁成半截、字露在電路下面
        for (from, to) in skip.into_iter().rev() {
            cx.out.drain(from..to);
        }
        let nets = nets(&cx.out[..top_end], &instances);
        // 「@name」這種是別張圖放它時才填的，不是作者寫的話
        let notes = (top.shapes.iter())
            .filter_map(|s| match s {
                Shape::Text { text, .. } if !text.trim().is_empty() && !text.starts_with('@') => {
                    Some(text.trim().to_owned())
                }
                _ => None,
            })
            .collect();
        let defaults = (top.template.into_iter())
            .filter(|(k, _)| k != "name")
            .collect();
        Ok(SchView {
            shapes: cx.out,
            instances,
            bounds,
            nets,
            notes,
            defaults,
        })
    }

    /// 讀本機的 .sch：符號只從 .sch 所在的資料夾和上一層找（`..`、絕對路徑、`.` 開頭的隱藏檔、連結指到外面的都不收，找不到畫成方框）；
    /// 上一層是家目錄或根目錄就不找（檔放在 ~/Downloads 時不會讀到 ~/.ssh 之類）
    pub fn open(path: &std::path::Path) -> Result<SchView, String> {
        let text = read_text(path)?.ok_or("電路圖檔超過 20MB 上限，或不是文字檔")?;
        let dir = path.parent().unwrap_or(std::path::Path::new("."));
        let home = ["HOME", "USERPROFILE"]
            .iter()
            .find_map(std::env::var_os)
            .and_then(|h| std::path::Path::new(&h).canonicalize().ok());
        let up = dir
            .canonicalize()
            .ok()
            .and_then(|d| d.parent().map(|p| p.to_path_buf()))
            .filter(|p| p.parent().is_some() && Some(p) != home.as_ref());
        let bases: Vec<_> = [dir.canonicalize().ok(), up]
            .into_iter()
            .flatten()
            .collect();
        SchView::parse(&text, |name| {
            let rel = std::path::Path::new(name);
            let plain = |r: &std::path::Path| {
                r.components().all(|c| {
                    matches!(c, std::path::Component::Normal(n) if !n.to_string_lossy().starts_with('.'))
                })
            };
            if !plain(rel) || name.is_empty() {
                return None;
            }
            bases.iter().find_map(|b| {
                let p = b.join(rel).canonicalize().ok()?;
                // 連結解開後也不能落在 . 開頭的地方（~/x.sym 指到 ~/.ssh）
                plain(p.strip_prefix(b).ok()?).then_some(())?;
                read_text(&p).ok().flatten()
            })
        })
    }

    /// 圖上 (x, y) 落在哪個元件裡；疊在一起的取範圍最小的
    pub fn instance_at(&self, x: f64, y: f64) -> Option<&Instance> {
        self.instances
            .iter()
            // 標題框不畫，也不能被選到
            .filter(|i| i.bbox.contains(x, y) && !is_title(&i.symbol))
            .min_by(|a, b| a.bbox.area().total_cmp(&b.bbox.area()))
    }

    /// 圖上真的元件有幾個：腳位、標籤和標題框不算
    pub fn parts(&self) -> usize {
        (self.instances.iter())
            .filter(|i| i.label.is_none() && i.symbol != PORT && !is_title(&i.symbol))
            .count()
    }

    /// 在 w×h 的畫面上以 (sx, sy) 為中心縮放；最小縮到整張的一半，不會滾一下就剩一個點
    pub fn zoom(&self, cam: &mut Camera, factor: f64, (sx, sy): (f64, f64), (w, h): (f64, f64)) {
        let least = (self.bounds).map_or(0., |b| Camera::fit(b, w, h).scale / 2.);
        let low = (least / cam.scale).min(1.);
        cam.zoom_at(if factor < low { low } else { factor }, sx, sy);
    }

    /// 圖下面那一行：選了網路先寫網路（導線常貼著元件，點它就是要看它）；
    /// 再來是指著的元件（`at` 是 instances 的索引）名字、符號、參數；都沒有寫有幾個元件
    pub fn info(&self, net: Option<usize>, at: Option<usize>) -> String {
        if let Some(n) = net.and_then(|n| self.nets.get(n)) {
            return self.net_info(n);
        }
        let Some(i) = at.and_then(|i| self.instances.get(i)) else {
            return match self.parts() {
                0 if !self.nets.is_empty() => "沒有元件，只有接線".into(),
                n => format!("{n} 個元件"),
            };
        };
        let mut s = format!("{}　{}", i.name, i.symbol);
        for (k, v) in &i.params {
            s.push_str(&format!("　{k}={v}"));
        }
        s
    }

    /// 「問 Natasha」替他問的那句：點著的網路，沒有就點著的元件（跟 [`SchView::info`] 同一個順序）；都沒點是 None
    pub fn ask(&self, net: Option<usize>, pick: Option<usize>) -> Option<String> {
        if let Some(n) = net.and_then(|n| self.nets.get(n)) {
            let name = n.name.as_ref().map(|s| format!(" {s}")).unwrap_or_default();
            return Some(format!(
                "電路圖上我點著的這條線{name}：訊號從哪裡來、送到哪裡、傳的是什麼？"
            ));
        }
        let i = pick.and_then(|i| self.instances.get(i))?;
        let at = (i.params.iter().find(|(k, _)| k == SRC_KEY))
            .map(|(_, v)| format!("（{v}）"))
            .unwrap_or_default();
        Some(format!(
            "電路圖上我點著的「{}」{at}在這個電路裡做什麼？",
            i.name
        ))
    }

    /// 「網路 D · 3 條導線 · M1.d、M2.d、R1.P」；標籤元件（lab_pin、ipin…）自己的接腳不列
    fn net_info(&self, n: &Net) -> String {
        const MAX: usize = 12;
        let pins: Vec<String> = (n.pins.iter())
            .filter_map(|&(i, k)| {
                let i = self.instances.get(i)?;
                let p = i.pins.get(k)?;
                (i.label.is_none() || i.pins.len() != 1).then(|| format!("{}.{}", i.name, p.name))
            })
            .collect();
        let mut s = format!(
            "網路 {} · {} 條導線",
            n.name.as_deref().unwrap_or("（沒有名字）"),
            n.wires.len()
        );
        if !pins.is_empty() {
            s.push_str(" · ");
            s.push_str(&pins[..pins.len().min(MAX)].join("、"));
            if pins.len() > MAX {
                s.push_str(&format!(" 等 {} 個接腳", pins.len()));
            }
        }
        s
    }

    /// 圖上 (x, y) 離 `tol` 以內最近的導線屬於哪個網路（nets 的索引）
    pub fn net_at(&self, x: f64, y: f64, tol: f64) -> Option<usize> {
        let mut best: Option<(f64, usize)> = None;
        for (n, net) in self.nets.iter().enumerate() {
            for w in &net.wires {
                let d = seg_dist(x, y, w);
                if d <= tol && best.is_none_or(|(b, _)| d < b) {
                    best = Some((d, n));
                }
            }
        }
        best.map(|(_, n)| n)
    }
}

/// 點到線段的距離
fn seg_dist(x: f64, y: f64, w: &[f64; 4]) -> f64 {
    let [x1, y1, x2, y2] = *w;
    let (dx, dy) = (x2 - x1, y2 - y1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 {
        (((x - x1) * dx + (y - y1) * dy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (x - x1 - t * dx).hypot(y - y1 - t * dy)
}

/// 座標比對用：取到 0.001（xschem 的座標本來是格點，存檔會有 .5、.25 這種）
fn key(v: f64) -> i64 {
    (v * 1000.0).round() as i64
}

/// 合併找根（union-find）
struct Dsu(Vec<usize>);

impl Dsu {
    fn find(&mut self, mut a: usize) -> usize {
        while self.0[a] != a {
            self.0[a] = self.0[self.0[a]];
            a = self.0[a];
        }
        a
    }
    fn union(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            self.0[a.max(b)] = a.min(b);
        }
    }
}

/// 算網路：`top` 是最上層畫出來的圖元（只看裡面的導線），標題框的接腳不算
fn nets(top: &[Shape], instances: &[Instance]) -> Vec<Net> {
    let wires: Vec<([f64; 4], Option<&str>)> = top
        .iter()
        .filter_map(|s| match s {
            Shape::Wire {
                x1,
                y1,
                x2,
                y2,
                label,
            } => Some(([*x1, *y1, *x2, *y2], label.as_deref())),
            _ => None,
        })
        .collect();
    let pins: Vec<(usize, usize, &Pin)> = instances
        .iter()
        .enumerate()
        .filter(|(_, i)| !is_title(&i.symbol))
        .flat_map(|(n, i)| i.pins.iter().enumerate().map(move |(k, p)| (n, k, p)))
        .collect();
    let nw = wires.len();
    let mut dsu = Dsu((0..nw + pins.len()).collect());
    // 水平線照 y、垂直線照 x 分組，查「這點落在哪些導線上」不用每條都比
    let mut horiz: HashMap<i64, Vec<usize>> = HashMap::new();
    let mut vert: HashMap<i64, Vec<usize>> = HashMap::new();
    let mut diag = vec![];
    for (n, (w, _)) in wires.iter().enumerate() {
        if key(w[1]) == key(w[3]) {
            horiz.entry(key(w[1])).or_default().push(n);
        } else if key(w[0]) == key(w[2]) {
            vert.entry(key(w[0])).or_default().push(n);
        } else {
            diag.push(n);
        }
    }
    let within = |v: i64, a: f64, b: f64| key(a.min(b)) <= v && v <= key(a.max(b));
    // shortcut: 斜線每個點都整批比一次；xschem 的圖幾乎都是直角線，斜線一多（上千條）才會慢
    let on = |x: f64, y: f64| -> Vec<usize> {
        let (kx, ky) = (key(x), key(y));
        let mut hit = vec![];
        for &n in horiz.get(&ky).into_iter().flatten() {
            let w = wires[n].0;
            if within(kx, w[0], w[2]) {
                hit.push(n);
            }
        }
        for &n in vert.get(&kx).into_iter().flatten() {
            let w = wires[n].0;
            if within(ky, w[1], w[3]) {
                hit.push(n);
            }
        }
        for &n in &diag {
            let w = wires[n].0;
            if within(kx, w[0], w[2]) && within(ky, w[1], w[3]) && seg_dist(x, y, &w) <= 1e-3 {
                hit.push(n);
            }
        }
        hit
    };
    for (n, (w, _)) in wires.iter().enumerate() {
        for (x, y) in [(w[0], w[1]), (w[2], w[3])] {
            for m in on(x, y) {
                dsu.union(n, m);
            }
        }
    }
    let mut at: HashMap<(i64, i64), usize> = HashMap::new();
    let mut labels: HashMap<&str, usize> = HashMap::new();
    for (k, &(i, _, p)) in pins.iter().enumerate() {
        let node = nw + k;
        for m in on(p.x, p.y) {
            dsu.union(node, m);
        }
        let first = *at.entry((key(p.x), key(p.y))).or_insert(node);
        dsu.union(node, first);
        let inst = &instances[i];
        if let (Some(l), 1) = (inst.label.as_deref(), inst.pins.len()) {
            let first = *labels.entry(l).or_insert(node);
            dsu.union(node, first);
        }
    }
    // 每個根一個網路，照第一次出現的順序（先導線、再接腳）
    let mut idx: HashMap<usize, usize> = HashMap::new();
    let mut out: Vec<(Net, Option<&str>)> = vec![];
    for node in 0..nw + pins.len() {
        let r = dsu.find(node);
        let n = *idx.entry(r).or_insert_with(|| {
            out.push((
                Net {
                    name: None,
                    wires: vec![],
                    pins: vec![],
                },
                None,
            ));
            out.len() - 1
        });
        let (net, wire_name) = &mut out[n];
        if node < nw {
            net.wires.push(wires[node].0);
            if wire_name.is_none() {
                *wire_name = wires[node].1;
            }
        } else {
            let (i, k, _) = pins[node - nw];
            net.pins.push((i, k));
            if net.name.is_none() && instances[i].pins.len() == 1 {
                net.name = instances[i].label.clone();
            }
        }
    }
    out.into_iter()
        .filter(|(n, _)| !n.wires.is_empty() || n.pins.len() >= 2)
        .map(|(mut n, w)| {
            if n.name.is_none() {
                n.name = w.map(str::to_string);
            }
            n
        })
        .collect()
}

/// xschem 的標題框符號：title.sym、title-2.sym、title-3.sym（可帶資料夾）
pub(crate) fn is_title(sym: &str) -> bool {
    let f = sym.rsplit('/').next().unwrap_or(sym);
    f.starts_with("title") && f.ends_with(".sym")
}

impl Bounds {
    pub fn contains(&self, x: f64, y: f64) -> bool {
        (self.x1..=self.x2).contains(&x) && (self.y1..=self.y2).contains(&y)
    }
    pub fn area(&self) -> f64 {
        (self.x2 - self.x1) * (self.y2 - self.y1)
    }
    fn add(b: &mut Option<Bounds>, x: f64, y: f64) {
        let n = b.get_or_insert(Bounds {
            x1: x,
            y1: y,
            x2: x,
            y2: y,
        });
        n.x1 = n.x1.min(x);
        n.y1 = n.y1.min(y);
        n.x2 = n.x2.max(x);
        n.y2 = n.y2.max(y);
    }
    fn of(shapes: &[Shape]) -> Option<Bounds> {
        let mut b = None;
        for s in shapes {
            match s {
                Shape::Wire { x1, y1, x2, y2, .. }
                | Shape::Line { x1, y1, x2, y2, .. }
                | Shape::Rect { x1, y1, x2, y2, .. } => {
                    Bounds::add(&mut b, *x1, *y1);
                    Bounds::add(&mut b, *x2, *y2);
                }
                Shape::Arc { cx, cy, r, .. } => {
                    Bounds::add(&mut b, cx - r, cy - r);
                    Bounds::add(&mut b, cx + r, cy + r);
                }
                Shape::Poly { pts, .. } => {
                    pts.iter().for_each(|(x, y)| Bounds::add(&mut b, *x, *y))
                }
                // 文字只算錨點：元件的框照這個點選，字不算。整張圖的範圍另外算字（[`add_words`]）
                Shape::Text { x, y, .. } => Bounds::add(&mut b, *x, *y),
            }
        }
        b
    }
}

/// `near` 再撐開到裝得下「起寫點在裡面」的字（元件旁邊的型號、值）；起寫點在外面的（標題、說明）不管
pub(crate) fn around_words(shapes: &[Shape], near: Bounds) -> Bounds {
    let mut b = Some(near);
    for s in shapes {
        if matches!(s, Shape::Text { x, y, .. } if near.contains(*x, *y)) {
            add_words(&mut b, s);
        }
    }
    b.unwrap_or(near)
}

/// 整張圖的範圍算進字：放整張時最右邊的腳位名字才不會被切掉。
/// shortcut: core 不知道字型寬度，一個字當 0.6 個字級寬（中文當 1 個）；要準再由畫面量字補
fn add_words(b: &mut Option<Bounds>, s: &Shape) {
    let Shape::Text {
        x,
        y,
        rot,
        flip,
        yscale,
        hcenter,
        text,
        ..
    } = s
    else {
        return;
    };
    // 同 nook-draw 的字級：xschem 的字高 40、大寫字高是字級的 0.72
    let px = 40. * yscale / 0.72;
    let wide = |c: char| if c.is_ascii() { 0.6 } else { 1. };
    // 原檔換行的分行畫：寬是最長那行，高照行數
    let row = |l: &str| px * l.chars().map(wide).sum::<f64>();
    let len = text.lines().map(row).fold(0., f64::max);
    let rows = text.lines().count().max(1) as f64;
    // 同 nook-draw 的行距
    let step = px * 65. / 40. * 0.72;
    if rot % 2 == 1 {
        // 直的字畫面上橫著寫、置中（nook-draw 的 sch::upright）：rot 1 往下、rot 3 往上，一組最多抓三行
        let tall = step * rows.max(3.);
        let up = if *hcenter {
            tall / 2.
        } else if (*rot == 3) != *flip {
            tall
        } else {
            0.
        };
        Bounds::add(b, x - len / 2., y - up);
        Bounds::add(b, x + len / 2., y - up + tall);
    } else {
        // 翻轉或轉半圈的往左長（兩個都有就抵消）；轉半圈的整塊在起寫點上面
        let left = match (*hcenter, *flip != (*rot == 2)) {
            (true, _) => len / 2.,
            (_, true) => len,
            _ => 0.,
        };
        let tall = px + step * (rows - 1.);
        let top = if *rot == 2 { y - tall } else { *y };
        Bounds::add(b, x - left, top);
        Bounds::add(b, x - left + len, top + tall);
    }
}

impl Camera {
    /// 整張圖放進 w×h 的畫面、置中，四邊留一點空
    pub fn fit(b: Bounds, w: f64, h: f64) -> Camera {
        let s = (w / (b.x2 - b.x1).max(1.0)).min(h / (b.y2 - b.y1).max(1.0)) * 0.95;
        let scale = if s.is_finite() {
            s.clamp(MIN_SCALE, MAX_SCALE)
        } else {
            1.0
        };
        Camera {
            scale,
            ox: w / 2.0 - (b.x1 + b.x2) / 2.0 * scale,
            oy: h / 2.0 - (b.y1 + b.y2) / 2.0 * scale,
        }
    }
    pub fn to_screen(&self, x: f64, y: f64) -> (f64, f64) {
        (x * self.scale + self.ox, y * self.scale + self.oy)
    }
    pub fn to_world(&self, sx: f64, sy: f64) -> (f64, f64) {
        ((sx - self.ox) / self.scale, (sy - self.oy) / self.scale)
    }
    /// 以螢幕上 (sx, sy)（滑鼠位置）為中心縮放：那一點底下的圖不動
    pub fn zoom_at(&mut self, factor: f64, sx: f64, sy: f64) {
        if !(factor.is_finite() && factor > 0.0) {
            return;
        }
        let (wx, wy) = self.to_world(sx, sy);
        self.scale = (self.scale * factor).clamp(MIN_SCALE, MAX_SCALE);
        self.ox = sx - wx * self.scale;
        self.oy = sy - wy * self.scale;
    }
    pub fn pan(&mut self, dx: f64, dy: f64) {
        self.ox += dx;
        self.oy += dy;
    }
}

// ---- 讀檔 ----

type Attrs = Vec<(String, String)>;

/// 一個檔讀出來、還沒展開的樣子
#[derive(Default)]
struct Doc {
    shapes: Vec<Shape>,
    /// 符號自己的座標
    pins: Vec<Pin>,
    /// 跟 pins 同順序，@#N:key 用（pinnumber…）
    pin_attrs: Vec<Attrs>,
    insts: Vec<RawInst>,
    /// K（舊檔是 G）的 `template=`：元件沒寫的屬性從這裡補（@ 代換用）
    template: Attrs,
}

struct RawInst {
    sym: String,
    x: f64,
    y: f64,
    rot: u8,
    flip: bool,
    attrs: Attrs,
    /// 存檔時 `embed=true` 的元件，符號直接寫在後面的 [ … ] 裡
    embedded: Option<Rc<Doc>>,
}

fn parse_file(text: &str, symbol: bool) -> Result<Doc, String> {
    if text.len() > MAX_FILE {
        return Err(format!("檔案太大（超過 {} MB）", MAX_FILE >> 20));
    }
    let mut lx = Lex {
        s: text,
        i: 0,
        line: 1,
    };
    let mut n = 0;
    parse_doc(&mut lx, if symbol { 1 } else { 0 }, false, &mut n)
}

/// `depth` 0 是最上層的 .sch，大於 0 是符號；`bracket` 是 [ … ] 內嵌的符號，讀到 ] 結束
fn parse_doc(lx: &mut Lex, depth: usize, bracket: bool, n_inst: &mut usize) -> Result<Doc, String> {
    if depth > MAX_DEPTH {
        return lx.err(&format!("內嵌符號超過 {MAX_DEPTH} 層"));
    }
    let mut d = Doc::default();
    let mut last_c = false;
    loop {
        if !lx.skip_ws() {
            return if bracket {
                lx.err("內嵌符號少了 ]")
            } else {
                Ok(d)
            };
        }
        let tag = lx.word()?;
        let after_c = std::mem::take(&mut last_c);
        match tag {
            "v" | "S" | "V" | "E" | "F" => {
                lx.braced()?;
            }
            "G" | "K" => {
                if let Some(t) = get(&attrs(&lx.braced()?), "template") {
                    d.template = attrs(t);
                }
            }
            "L" => {
                let layer = lx.layer()?;
                let (x1, y1, x2, y2) = (lx.num()?, lx.num()?, lx.num()?, lx.num()?);
                lx.braced()?;
                d.shapes.push(Shape::Line {
                    layer,
                    x1,
                    y1,
                    x2,
                    y2,
                });
            }
            "B" => {
                let layer = lx.layer()?;
                let (x1, y1, x2, y2) = (lx.num()?, lx.num()?, lx.num()?, lx.num()?);
                let p = attrs(&lx.braced()?);
                if layer == PIN_LAYER {
                    // 沒名字的也算一個腳位：@#N 照圖層 5 方框的順序數
                    let name = get(&p, "name").unwrap_or_default().into();
                    d.pins.push(Pin {
                        name,
                        x: (x1 + x2) / 2.0,
                        y: (y1 + y2) / 2.0,
                        note: None,
                    });
                    d.pin_attrs.push(p.clone());
                }
                let fill = fill(&p, Fill::Pattern);
                d.shapes.push(rect(layer, (x1, y1), (x2, y2), fill));
            }
            "A" => {
                let layer = lx.layer()?;
                let (cx, cy, r, start, sweep) =
                    (lx.num()?, lx.num()?, lx.num()?, lx.num()?, lx.num()?);
                let fill = fill(&attrs(&lx.braced()?), Fill::None);
                d.shapes.push(Shape::Arc {
                    layer,
                    cx,
                    cy,
                    r,
                    start,
                    sweep,
                    fill,
                });
            }
            "P" => {
                let layer = lx.layer()?;
                let n = lx.int(u32::MAX)?;
                // 不照 n 預先配置：n 是檔案說的，可能是亂寫的大數
                let mut pts = Vec::new();
                for _ in 0..n {
                    pts.push((lx.num()?, lx.num()?));
                }
                let fill = fill(&attrs(&lx.braced()?), Fill::None);
                d.shapes.push(Shape::Poly { layer, pts, fill });
            }
            "T" => {
                let text = lx.braced()?;
                let (x, y) = (lx.num()?, lx.num()?);
                let (rot, flip) = (lx.int(3)? as u8, lx.int(1)? == 1);
                let (xscale, yscale) = (lx.num()?, lx.num()?);
                let p = attrs(&lx.braced()?);
                let hide = get(&p, "hide");
                if hide == Some("true") || (depth > 0 && hide == Some("instance")) {
                    continue;
                }
                let default_layer = if depth > 0 { SYM_LAYER } else { TEXT_LAYER };
                d.shapes.push(Shape::Text {
                    layer: get(&p, "layer")
                        .and_then(|l| l.parse().ok())
                        .unwrap_or(default_layer),
                    x,
                    y,
                    rot,
                    flip,
                    xscale,
                    yscale,
                    hcenter: get(&p, "hcenter") == Some("true"),
                    vcenter: get(&p, "vcenter") == Some("true"),
                    text,
                });
            }
            "N" => {
                let (x1, y1, x2, y2) = (lx.num()?, lx.num()?, lx.num()?, lx.num()?);
                let label = get(&attrs(&lx.braced()?), "lab").map(String::from);
                d.shapes.push(Shape::Wire {
                    x1,
                    y1,
                    x2,
                    y2,
                    label,
                });
            }
            "C" => {
                *n_inst += 1;
                if *n_inst > MAX_INSTANCES {
                    return lx.err(&format!("元件超過 {MAX_INSTANCES} 個"));
                }
                let sym = lx.braced()?;
                let (x, y) = (lx.num()?, lx.num()?);
                let (rot, flip) = (lx.int(3)? as u8, lx.int(1)? == 1);
                let attrs = attrs(&lx.braced()?);
                d.insts.push(RawInst {
                    sym,
                    x,
                    y,
                    rot,
                    flip,
                    attrs,
                    embedded: None,
                });
                last_c = true;
            }
            "[" if after_c => {
                let e = parse_doc(lx, depth + 1, true, n_inst)?;
                if let Some(i) = d.insts.last_mut() {
                    i.embedded = Some(Rc::new(e));
                }
            }
            "]" if bracket => return Ok(d),
            _ => {
                return lx.err(&format!(
                    "看不懂的記錄「{}」",
                    tag.chars().take(20).collect::<String>()
                ))
            }
        }
    }
}

struct Lex<'a> {
    s: &'a str,
    i: usize,
    line: usize,
}

impl<'a> Lex<'a> {
    fn err<T>(&self, m: &str) -> Result<T, String> {
        Err(format!("第 {} 行：{m}", self.line))
    }
    /// 跳過空白；回「後面還有東西」
    fn skip_ws(&mut self) -> bool {
        let b = self.s.as_bytes();
        while self.i < b.len() && b[self.i].is_ascii_whitespace() {
            self.line += (b[self.i] == b'\n') as usize;
            self.i += 1;
        }
        self.i < b.len()
    }
    fn word(&mut self) -> Result<&'a str, String> {
        if !self.skip_ws() {
            return self.err("檔案沒寫完");
        }
        let b = self.s.as_bytes();
        let st = self.i;
        // 只在 ASCII 空白切，不會切在多位元組字中間
        while self.i < b.len() && !b[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
        Ok(&self.s[st..self.i])
    }
    fn num(&mut self) -> Result<f64, String> {
        let w = self.word()?;
        match w.parse::<f64>() {
            Ok(v) if v.is_finite() && v.abs() < 1e12 => Ok(v),
            _ => self.err(&format!(
                "「{}」不是座標或數字",
                w.chars().take(20).collect::<String>()
            )),
        }
    }
    fn int(&mut self, max: u32) -> Result<u32, String> {
        let v = self.num()?;
        if v.fract() == 0.0 && (0.0..=max as f64).contains(&v) {
            Ok(v as u32)
        } else {
            self.err(&format!("{v} 不在 0–{max}"))
        }
    }
    fn layer(&mut self) -> Result<u8, String> {
        Ok(self.int(255)? as u8)
    }
    /// {…}：同 xschem 的 load_ascii_string，反斜線讓下一個字照字面（\{ \} \\），第一個沒跳脫的 } 結束，可以跨行
    fn braced(&mut self) -> Result<String, String> {
        if !self.skip_ws() || self.s.as_bytes()[self.i] != b'{' {
            return self.err("這裡要 {…}");
        }
        let start = self.line;
        self.i += 1;
        let mut out = String::new();
        let mut esc = false;
        let s = self.s;
        for (k, c) in s[self.i..].char_indices() {
            self.line += (c == '\n') as usize;
            if c == '\r' {
                continue;
            }
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
                continue;
            } else if c == '}' {
                self.i += k + 1;
                return Ok(out);
            }
            out.push(c);
        }
        Err(format!("第 {start} 行：{{ 沒有收尾"))
    }
}

/// 屬性字串：空白分開的 key=value；value 可以用 "…" 包住含空白，裡面的 \" \\ 照字面
fn attrs(s: &str) -> Attrs {
    let mut out = Vec::new();
    let mut it = s.chars().peekable();
    loop {
        while it.next_if(|c| c.is_whitespace()).is_some() {}
        if it.peek().is_none() {
            return out;
        }
        let mut key = String::new();
        while let Some(c) = it.next_if(|c| !c.is_whitespace() && *c != '=') {
            key.push(c);
        }
        if it.next_if_eq(&'=').is_none() {
            continue; // 沒有 = 的字略過
        }
        let (mut val, mut quoted, mut esc) = (String::new(), false, false);
        while let Some(&c) = it.peek() {
            if c.is_whitespace() && !quoted && !esc {
                break;
            }
            it.next();
            match c {
                _ if esc => {
                    val.push(c);
                    esc = false;
                }
                '\\' => esc = true,
                '"' => quoted = !quoted,
                _ => val.push(c),
            }
        }
        out.push((key, val));
    }
}

fn get<'a>(a: &'a [(String, String)], k: &str) -> Option<&'a str> {
    a.iter().find(|(key, _)| key == k).map(|(_, v)| v.as_str())
}

fn fill(a: &[(String, String)], default: Fill) -> Fill {
    match get(a, "fill") {
        Some("full") => Fill::Full,
        Some("true") => Fill::Pattern,
        Some("false") => Fill::None,
        _ => default,
    }
}

fn rect(layer: u8, a: (f64, f64), b: (f64, f64), fill: Fill) -> Shape {
    Shape::Rect {
        layer,
        x1: a.0.min(b.0),
        y1: a.1.min(b.1),
        x2: a.0.max(b.0),
        y2: a.1.max(b.1),
        fill,
    }
}

/// 找不到的符號：標名字的方框
fn missing(name: &str) -> Doc {
    let mut d = Doc::default();
    d.shapes
        .push(rect(SYM_LAYER, (-20.0, -20.0), (20.0, 20.0), Fill::None));
    d.shapes.push(Shape::Text {
        layer: SYM_LAYER,
        x: 0.0,
        y: 0.0,
        rot: 0,
        flip: false,
        xscale: 0.2,
        yscale: 0.2,
        hcenter: true,
        vcenter: true,
        text: name.into(),
    });
    d
}

/// 符號文字裡的 @屬性 換成元件的值（元件沒寫就用符號 template 的，都沒有就空白，同 xschem 的 translate）；
/// `@#N:key` 是符號第 N 個腳位的屬性（例如 pinnumber）。模擬才有的值（spice_get_*、net_name）和 xschem 內建的
/// （path、schname_ext、time_last_modified）沒有，給空白。結果超過 `room` 位元組就停（呼叫端回錯誤），
/// 不先把「@x@x@x…」放大成幾 GB 的字串
fn subst(s: &str, i: &RawInst, sym: &Doc, room: usize) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        rest = &rest[c.len_utf8()..];
        match c {
            // 反斜線讓下一個字照字面：符號裡常寫 @w\\/@l（讀完 {…} 是 @w\/@l），畫出來是 W/L
            '\\' => {
                if let Some(n) = rest.chars().next() {
                    out.push(n);
                    rest = &rest[n.len_utf8()..];
                }
            }
            '@' => {
                let pin = rest.strip_prefix('#').and_then(|r| {
                    let d = r.find(|c: char| !c.is_ascii_digit())?;
                    Some((r[..d].parse::<usize>().ok()?, r[d..].strip_prefix(':')?))
                });
                let r = pin.map_or(rest, |(_, r)| r);
                let n = r
                    .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .unwrap_or(r.len());
                if n == 0 {
                    out.push('@');
                    continue;
                }
                let key = &r[..n];
                let v = match pin {
                    Some((p, _)) => sym.pin_attrs.get(p).and_then(|a| get(a, key)),
                    None if key == "symname" => Some(i.sym.trim_end_matches(".sym")),
                    None => get(&i.attrs, key).or_else(|| get(&sym.template, key)),
                };
                out.push_str(v.unwrap_or(""));
                if out.len() > room {
                    break;
                }
                rest = &r[n..];
            }
            c => out.push(c),
        }
    }
    out
}

// ---- 展開 ----

/// 仿射轉換：x' = a·x + b·y + tx，y' = c·x + d·y + ty（只會是 90 度的倍數加鏡像）
#[derive(Clone, Copy)]
struct Xf {
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    tx: f64,
    ty: f64,
}

impl Xf {
    const ID: Xf = Xf {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        tx: 0.0,
        ty: 0.0,
    };

    /// 同 xschem 的 ROTATION：先左右鏡像（x 變號）再轉；y 往下，rot 1 在畫面上是順時針 90 度
    fn place(x: f64, y: f64, rot: u8, flip: bool) -> Xf {
        let (a, b, c, d) = match rot {
            0 => (1.0, 0.0, 0.0, 1.0),
            1 => (0.0, -1.0, 1.0, 0.0),
            2 => (-1.0, 0.0, 0.0, -1.0),
            _ => (0.0, 1.0, -1.0, 0.0),
        };
        let f = if flip { -1.0 } else { 1.0 };
        Xf {
            a: a * f,
            b,
            c: c * f,
            d,
            tx: x,
            ty: y,
        }
    }
    /// 先套 self 再套 outer
    fn then(&self, o: &Xf) -> Xf {
        Xf {
            a: o.a * self.a + o.b * self.c,
            b: o.a * self.b + o.b * self.d,
            c: o.c * self.a + o.d * self.c,
            d: o.c * self.b + o.d * self.d,
            tx: o.a * self.tx + o.b * self.ty + o.tx,
            ty: o.c * self.tx + o.d * self.ty + o.ty,
        }
    }
    fn pt(&self, x: f64, y: f64) -> (f64, f64) {
        (
            self.a * x + self.b * y + self.tx,
            self.c * x + self.d * y + self.ty,
        )
    }
    /// 拆回 xschem 的 (rot, flip)：矩陣 = 轉 rot × 鏡像
    fn rot_flip(&self) -> (u8, bool) {
        let flip = self.a * self.d - self.b * self.c < 0.0;
        let (a, c) = if flip {
            (-self.a, -self.c)
        } else {
            (self.a, self.c)
        };
        let rot = if a > 0.5 {
            0
        } else if c > 0.5 {
            1
        } else if a < -0.5 {
            2
        } else {
            3
        };
        (rot, flip)
    }

    fn shape(&self, s: &Shape) -> Shape {
        let (rot, flip) = self.rot_flip();
        match s {
            Shape::Wire {
                x1,
                y1,
                x2,
                y2,
                label,
            } => {
                let ((x1, y1), (x2, y2)) = (self.pt(*x1, *y1), self.pt(*x2, *y2));
                Shape::Wire {
                    x1,
                    y1,
                    x2,
                    y2,
                    label: label.clone(),
                }
            }
            Shape::Line {
                layer,
                x1,
                y1,
                x2,
                y2,
            } => {
                let ((x1, y1), (x2, y2)) = (self.pt(*x1, *y1), self.pt(*x2, *y2));
                Shape::Line {
                    layer: *layer,
                    x1,
                    y1,
                    x2,
                    y2,
                }
            }
            Shape::Rect {
                layer,
                x1,
                y1,
                x2,
                y2,
                fill,
            } => rect(*layer, self.pt(*x1, *y1), self.pt(*x2, *y2), *fill),
            Shape::Arc {
                layer,
                cx,
                cy,
                r,
                start,
                sweep,
                fill,
            } => {
                let (cx, cy) = self.pt(*cx, *cy);
                // 同 xschem draw_symbol：鏡像把 [a, a+b] 翻成 [180-a-b, 180-a]，每轉一次 -90 度
                let rf = rot as f64;
                let st = if flip {
                    270.0 * rf + 180.0 - sweep - start
                } else {
                    start + 270.0 * rf
                };
                Shape::Arc {
                    layer: *layer,
                    cx,
                    cy,
                    r: *r,
                    start: st.rem_euclid(360.0),
                    sweep: *sweep,
                    fill: *fill,
                }
            }
            Shape::Poly { layer, pts, fill } => Shape::Poly {
                layer: *layer,
                pts: pts.iter().map(|(x, y)| self.pt(*x, *y)).collect(),
                fill: *fill,
            },
            Shape::Text {
                layer,
                x,
                y,
                rot: tr,
                flip: tf,
                xscale,
                yscale,
                hcenter,
                vcenter,
                text,
            } => {
                let (x, y) = self.pt(*x, *y);
                // 同 xschem draw_symbol 的文字方向
                let r = if flip && tr & 1 == 1 { rot + 2 } else { rot };
                Shape::Text {
                    layer: *layer,
                    x,
                    y,
                    rot: (tr + r) & 3,
                    flip: flip ^ tf,
                    xscale: *xscale,
                    yscale: *yscale,
                    hcenter: *hcenter,
                    vcenter: *vcenter,
                    text: text.clone(),
                }
            }
        }
    }
}

struct Ctx<'f> {
    resolve: &'f mut dyn FnMut(&str) -> Option<String>,
    cache: HashMap<String, Rc<Doc>>,
    n_inst: usize,
    /// 已展開的多邊形點數、文字位元組（對 MAX_POINTS、MAX_TEXT）
    n_pts: usize,
    n_text: usize,
    out: Vec<Shape>,
}

impl Ctx<'_> {
    /// 一個檔自己的圖元；`inst` 是放這個符號的元件（換 @屬性 用）
    fn shapes(&mut self, doc: &Doc, t: &Xf, inst: Option<&RawInst>) -> Result<(), String> {
        if self.out.len() + doc.shapes.len() > MAX_SHAPES {
            return Err(format!("展開後的圖元超過 {MAX_SHAPES} 個"));
        }
        for s in &doc.shapes {
            if let Shape::Poly { pts, .. } = s {
                self.n_pts += pts.len();
                if self.n_pts > MAX_POINTS {
                    return Err(format!("展開後的多邊形點數超過 {MAX_POINTS} 個"));
                }
            }
            let mut s = t.shape(s);
            if let Shape::Text { text, .. } = &mut s {
                if let Some(i) = inst {
                    *text = subst(text, i, doc, MAX_TEXT - self.n_text);
                }
                self.n_text += text.len();
                if self.n_text > MAX_TEXT {
                    return Err(format!("展開後的文字超過 {} MB", MAX_TEXT >> 20));
                }
            }
            self.out.push(s);
        }
        Ok(())
    }

    /// 放一個元件：符號展開到 out，回符號和它的轉換（算腳位用）
    fn place(&mut self, i: &RawInst, parent: &Xf, depth: usize) -> Result<(Rc<Doc>, Xf), String> {
        self.n_inst += 1;
        if self.n_inst > MAX_INSTANCES {
            return Err(format!("元件超過 {MAX_INSTANCES} 個（含符號裡的）"));
        }
        if depth > MAX_DEPTH {
            return Err(format!("符號 {} 巢狀超過 {MAX_DEPTH} 層", i.sym));
        }
        let sym = match &i.embedded {
            Some(d) => d.clone(),
            None => self.symbol(&i.sym)?,
        };
        let t = Xf::place(i.x, i.y, i.rot, i.flip).then(parent);
        self.shapes(&sym, &t, Some(i))?;
        for c in &sym.insts {
            self.place(c, &t, depth + 1)?;
        }
        Ok((sym, t))
    }

    fn symbol(&mut self, name: &str) -> Result<Rc<Doc>, String> {
        if let Some(d) = self.cache.get(name) {
            return Ok(d.clone());
        }
        let d = match (self.resolve)(name) {
            Some(text) => parse_file(&text, true).map_err(|e| format!("符號 {name}：{e}"))?,
            None => missing(name),
        };
        let d = Rc::new(d);
        self.cache.insert(name.to_string(), d.clone());
        Ok(d)
    }
}

/// 讀文字檔，最多 [`MAX_FILE`]；太大或不是 UTF-8 回 None，開不了回錯誤
fn read_text(path: &std::path::Path) -> Result<Option<String>, String> {
    use std::io::Read;
    let mut b = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_FILE as u64 + 1).read_to_end(&mut b))
        .map_err(|e| format!("讀不了電路圖檔：{e}"))?;
    Ok((b.len() <= MAX_FILE)
        .then(|| String::from_utf8(b).ok())
        .flatten())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RES: &str = "v {xschem version=3.4.5 file_version=1.2}
K {type=resistor
template=\"name=R1 value=1k\"}
L 4 0 -30 0 30 {}
B 5 -2.5 -32.5 2.5 -27.5 {name=P dir=inout}
B 5 -2.5 27.5 2.5 32.5 {name=M dir=inout pinnumber=2}
T {@name} 15 -10 0 0 0.2 0.2 {}
T {@value\\\\/@m #@#1:pinnumber @#9:x @#} 15 35 0 0 0.2 0.2 {}
T {@value} 15 5 0 0 0.2 0.2 {}
T {@model} 15 20 0 0 0.2 0.2 {}
T {secret} 0 0 0 0 0.2 0.2 {hide=instance}
";

    fn syms(name: &str) -> Option<String> {
        match name {
            "res.sym" => Some(RES.into()),
            "dot.sym" => Some("B 5 8 3 12 7 {name=X}\nL 4 0 0 10 5 {}\nA 4 0 0 10 30 60 {}\nT {t} 10 5 1 0 0.1 0.1 {}\n".into()),
            "self.sym" => Some("C {self.sym} 0 0 0 0 {name=x}\n".into()),
            _ => None,
        }
    }

    #[test]
    fn 導線和元件展開_文字換屬性() {
        let sch = "v {xschem version=3.4.5 file_version=1.2}
G {}
N 100 -130 100 -200 {lab=VOUT}
N 0 0 50 0 {}
C {res.sym} 100 -100 0 0 {name=R3 value=10k m=1}
T {Title} 0 -300 0 0 0.4 0.4 {font=Monospace layer=8}
";
        let v = SchView::parse(sch, syms).unwrap();
        assert!(v.shapes.contains(&Shape::Wire {
            x1: 100.0,
            y1: -130.0,
            x2: 100.0,
            y2: -200.0,
            label: Some("VOUT".into())
        }));
        assert!(v.shapes.contains(&Shape::Wire {
            x1: 0.0,
            y1: 0.0,
            x2: 50.0,
            y2: 0.0,
            label: None
        }));
        assert!(v.shapes.contains(&Shape::Line {
            layer: 4,
            x1: 100.0,
            y1: -130.0,
            x2: 100.0,
            y2: -70.0
        }));
        let texts: Vec<(&str, u8)> = v
            .shapes
            .iter()
            .filter_map(|s| match s {
                Shape::Text { text, layer, .. } => Some((text.as_str(), *layer)),
                _ => None,
            })
            .collect();
        // @model 元件和 template 都沒有 → 空白；hide=instance 不畫
        assert_eq!(
            texts,
            [
                ("Title", 8),
                ("R3", SYM_LAYER),
                ("10k/1 #2  @#", SYM_LAYER),
                ("10k", SYM_LAYER),
                ("", SYM_LAYER)
            ]
        );
        let r = &v.instances[0];
        assert_eq!((r.name.as_str(), r.symbol.as_str()), ("R3", "res.sym"));
        assert_eq!(r.params, [("value".to_string(), "10k".to_string())]);
        assert_eq!(
            r.pins,
            [
                Pin {
                    name: "P".into(),
                    x: 100.0,
                    y: -130.0,
                    note: None
                },
                Pin {
                    name: "M".into(),
                    x: 100.0,
                    y: -70.0,
                    note: None
                }
            ]
        );
        assert_eq!(
            r.bbox,
            Bounds {
                x1: 97.5,
                y1: -132.5,
                x2: 115.0,
                y2: -65.0
            }
        );
        assert_eq!(
            v.instance_at(100.0, -100.0).map(|i| i.name.as_str()),
            Some("R3")
        );
        assert!(v.instance_at(0.0, 0.0).is_none());
        assert_eq!(
            v.bounds,
            Some(Bounds {
                x1: 0.0,
                y1: -300.0,
                x2: 145.0,
                y2: 0.0
            })
        );
    }

    // mutation：範圍不算字 → 最右邊的腳位名字被畫面切掉；不限一成 → 圖上有整段模擬指令時電路縮成一小塊
    #[test]
    fn 整張的範圍算進字_最多多一成() {
        let b = |text: &str, rot: u8, size: f64| {
            let sch =
                format!("L 4 0 0 800 400 {{}}\nT {{{text}}} 800 400 {rot} 0 {size} {size} {{}}\n");
            SchView::parse(&sch, |_| None).unwrap().bounds.unwrap()
        };
        let r = b("OUT", 0, 0.2);
        assert!(r.x2 > 815. && r.x2 < 830., "{r:?}");
        // 翻轉的往左長、轉半圈的往左上長
        for (rot, flip, up) in [(0, 1, false), (2, 0, true)] {
            let sch = format!("L 4 0 0 800 400 {{}}\nT {{OUT}} 0 0 {rot} {flip} 0.2 0.2 {{}}\n");
            let r = SchView::parse(&sch, |_| None).unwrap().bounds.unwrap();
            assert!(
                r.x1 < -15. && r.x2 == 800. && (r.y1 < 0.) == up,
                "{rot} {flip} {r:?}"
            );
        }
        // 翻轉的直字往反方向長：rot 1 往上、rot 3 往下
        for (rot, up) in [(1, true), (3, false)] {
            let sch = format!("L 4 0 0 800 400 {{}}\nT {{OUT}} 0 0 {rot} 1 0.2 0.2 {{}}\n");
            let r = SchView::parse(&sch, |_| None).unwrap().bounds.unwrap();
            assert_eq!(r.y1 < 0., up, "{rot} {r:?}");
        }
        let r = b("OUT", 1, 0.2);
        assert!(r.y2 > 430. && r.y2 < 445. && r.y1 == 0., "{r:?}");
        // 整段指令：寬照最長那行、高照行數（最多一成）
        let r = b(&"tran 1n 100n\n".repeat(3), 0, 0.2);
        assert!(
            r.x2 > 875. && r.x2 <= 880. && r.y2 > 435. && r.y2 < 440.,
            "{r:?}"
        );
        let r = b(&"tran 1n 100n\n".repeat(20), 0, 0.2);
        assert_eq!(r.y2, 480., "{r:?}");
        let r = b("OUT", 3, 1e9);
        assert_eq!((r.x1, r.y1, r.x2), (-80., -80., 880.), "{r:?}");
    }

    // mutation：標題框還算進 fit 範圍（電路縮成一小塊）、整張只有標題框時沒範圍 → 紅
    #[test]
    fn 標題框不算進_fit_範圍() {
        let sch = "L 4 0 0 100 -50 {}\nC {title.sym} 0 0 0 0 {name=x1}\n";
        let resolve = |n: &str| (n == "title.sym").then(|| "L 6 0 -30 1180 -30 {}\n".to_string());
        let b = SchView::parse(sch, resolve).unwrap().bounds.unwrap();
        assert_eq!((b.x2, b.y1), (100.0, -50.0), "只算電路");
        let v = SchView::parse(sch, resolve).unwrap();
        assert_eq!(v.shapes.len(), 1, "標題框的線不畫");
        assert!(
            v.instance_at(500.0, -30.0).is_none(),
            "看不見的標題框不能被選到"
        );
        let only = SchView::parse("C {title.sym} 0 0 0 0 {name=x1}\n", resolve)
            .unwrap()
            .bounds
            .unwrap();
        assert_eq!(only.x2, 1180.0, "整張都是標題框時退回全部");
        let v = SchView::parse("C {title.sym} 0 0 0 0 {name=x1}\n", resolve).unwrap();
        assert_eq!(v.shapes.len(), 1, "整張都是標題框時照畫");
    }

    #[test]
    fn 旋轉_0到3_和鏡像的座標() {
        // 符號裡腳位中心 (10,5)；元件放在 (100,200)
        let want = [
            ((0, 0), (110.0, 205.0)),
            ((1, 0), (95.0, 210.0)),
            ((2, 0), (90.0, 195.0)),
            ((3, 0), (105.0, 190.0)),
            ((0, 1), (90.0, 205.0)),
            ((1, 1), (95.0, 190.0)),
            ((2, 1), (110.0, 195.0)),
            ((3, 1), (105.0, 210.0)),
        ];
        for ((rot, flip), (px, py)) in want {
            let sch = format!("C {{dot.sym}} 100 200 {rot} {flip} {{name=U1}}\n");
            let v = SchView::parse(&sch, syms).unwrap();
            assert_eq!(
                v.instances[0].pins,
                [Pin {
                    name: "X".into(),
                    x: px,
                    y: py,
                    note: None
                }],
                "rot {rot} flip {flip}"
            );
            // 線的終點 (10,5) 跟腳位落在同一點
            assert!(v
                .shapes
                .iter()
                .any(|s| matches!(s, Shape::Line { x2, y2, .. } if (*x2, *y2) == (px, py))));
            for s in &v.shapes {
                match s {
                    // 圓弧起點要等於原本起點 (10cos30, -10sin30) 轉過去的位置
                    Shape::Arc {
                        cx,
                        cy,
                        r,
                        start,
                        sweep,
                        ..
                    } => {
                        assert_eq!((*cx, *cy, *r, *sweep), (100.0, 200.0, 10.0, 60.0));
                        let xf = Xf::place(100.0, 200.0, rot, flip == 1);
                        let a = (if flip == 1 { start + sweep } else { *start }).to_radians();
                        let (ex, ey) = xf.pt(
                            10.0 * 30f64.to_radians().cos(),
                            -10.0 * 30f64.to_radians().sin(),
                        );
                        assert!(
                            (cx + r * a.cos() - ex).abs() < 1e-9
                                && (cy - r * a.sin() - ey).abs() < 1e-9,
                            "arc rot {rot} flip {flip}"
                        );
                    }
                    // 文字本身 rot 1：照 xschem 的公式
                    Shape::Text {
                        rot: r,
                        flip: f,
                        x,
                        y,
                        ..
                    } => {
                        let er = (1 + if flip == 1 { rot + 2 } else { rot }) & 3;
                        assert_eq!((*r, *f, *x, *y), (er, flip == 1, px, py));
                    }
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn 開檔_符號只從本資料夾和上一層找() {
        let root = std::env::temp_dir().join(format!("nook-sch-open-{}", std::process::id()));
        let (top, sub) = (root.join("lib"), root.join("lib/proj"));
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(root.join("out.sym"), "L 4 0 0 99 99 {}\n").unwrap();
        std::fs::write(top.join("up.sym"), "L 4 0 0 10 0 {}\n").unwrap();
        std::fs::write(sub.join("here.sym"), "L 4 0 0 0 10 {}\n").unwrap();
        std::fs::create_dir_all(sub.join(".hid")).unwrap();
        std::fs::write(sub.join(".hid/h.sym"), "L 4 0 0 77 77 {}\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(sub.join(".hid/h.sym"), sub.join("ln.sym")).unwrap();
        let sch = sub.join("a.sch");
        std::fs::write(
            &sch,
            "C {here.sym} 0 0 0 0 {name=A}\nC {up.sym} 0 0 0 0 {name=B}\n\
             C {../out.sym} 0 0 0 0 {name=C}\nC {../../out.sym} 0 0 0 0 {name=D}\n\
             C {.hid/h.sym} 0 0 0 0 {name=F}\nC {ln.sym} 0 0 0 0 {name=G}\n",
        )
        .unwrap();
        let abs = root.join("out.sym");
        let with_abs = format!(
            "{}C {{{}}} 0 0 0 0 {{name=E}}\n",
            std::fs::read_to_string(&sch).unwrap(),
            abs.display()
        );
        std::fs::write(&sch, with_abs).unwrap();
        let v = SchView::open(&sch).unwrap();
        let lines: Vec<_> = v
            .shapes
            .iter()
            .filter_map(|s| match s {
                Shape::Line { x2, y2, .. } => Some((*x2, *y2)),
                _ => None,
            })
            .collect();
        // here.sym、up.sym 讀到；../out.sym（上一層的上一層）和絕對路徑不讀
        assert!(lines.contains(&(0.0, 10.0)) && lines.contains(&(10.0, 0.0)));
        assert!(!lines.contains(&(99.0, 99.0)), "{lines:?}");
        // . 開頭的隱藏資料夾不讀（~/.ssh 之類），連結指進去的也不讀
        assert!(!lines.contains(&(77.0, 77.0)), "{lines:?}");
        assert_eq!(v.instances.len(), 7);
        assert!(SchView::open(&sub.join("沒有.sch")).is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn 屬性括號和跳脫() {
        let sch = "T {a \\{b\\} c\\\\d
second line} 0 0 0 0 0.2 0.2 {}
C {nope.sym} 0 0 0 0 {name=C4 m=1
 value=10u device=\"tantalium capacitor\" note=\"say \\\\\"hi\\\\\"\" W=\"1 2\"}
";
        let v = SchView::parse(sch, |_| None).unwrap();
        assert!(
            matches!(&v.shapes[0], Shape::Text { text, .. } if text == "a {b} c\\d\nsecond line")
        );
        let a = attrs("name=C4 device=\"tantalium capacitor\" note=\"say \\\"hi\\\"\" lone x=");
        assert_eq!(get(&a, "device"), Some("tantalium capacitor"));
        assert_eq!(get(&a, "note"), Some("say \"hi\""));
        assert_eq!(get(&a, "x"), Some(""));
        assert_eq!(get(&a, "lone"), None);
        let c = &v.instances[0];
        assert_eq!(c.name, "C4");
        assert_eq!(
            c.params,
            [
                ("value".to_string(), "10u".to_string()),
                ("W".to_string(), "1 2".to_string())
            ]
        );
    }

    #[test]
    fn 找不到符號畫成標名字的方框_內嵌符號照用() {
        let sch = "C {lost/thing.sym} 50 50 0 0 {name=X1}
C {emb.sym} 0 0 1 0 {name=E1 embed=true}
[
v {xschem version=3.4.5 file_version=1.2}
L 4 0 0 10 0 {}
]
";
        let v = SchView::parse(sch, |_| None).unwrap();
        assert!(v.shapes.contains(&Shape::Rect {
            layer: SYM_LAYER,
            x1: 30.0,
            y1: 30.0,
            x2: 70.0,
            y2: 70.0,
            fill: Fill::None
        }));
        assert!(v.shapes.iter().any(|s| matches!(s, Shape::Text { text, x, y, .. } if text == "lost/thing.sym" && (*x, *y) == (50.0, 50.0))));
        assert_eq!(
            v.instances[0].bbox,
            Bounds {
                x1: 30.0,
                y1: 30.0,
                x2: 70.0,
                y2: 70.0
            }
        );
        // 內嵌的 rot 1：(10,0) → (0,10)
        assert!(v.shapes.contains(&Shape::Line {
            layer: 4,
            x1: 0.0,
            y1: 0.0,
            x2: 0.0,
            y2: 10.0
        }));
        assert_eq!(v.instances.len(), 2);
    }

    #[test]
    fn 壞檔和超量回錯誤不_panic() {
        let bad = [
            "L 4 0 0 10 {}",                             // 少一個數
            "L 4 0 0 10 x {}",                           // 不是數字
            "L 4 0 0 nan 1 {}",                          // NaN
            "N 0 0 1 1 {lab=a",                          // 括號沒收
            "C {r.sym} 0 0 7 0 {}",                      // rot 超過 3
            "C {r.sym} 0 0 0 0.5 {}",                    // flip 不是整數
            "Q 1 2",                                     // 看不懂的記錄
            "[\nL 4 0 0 1 1 {}\n]",                      // [ 前面不是 C
            "C {e.sym} 0 0 0 0 {}\n[\nL 4 0 0 1 1 {}\n", // 少了 ]
            "P 4 99999999 0 0 {}",                       // 點數亂寫
            "L 300 0 0 1 1 {}",                          // 圖層超過
            "T {x} 0 0 0 0 0.2 0.2 garbage",             // 少 {}
        ];
        for s in bad {
            assert!(SchView::parse(s, syms).is_err(), "{s}");
        }
        assert!(SchView::parse("C {self.sym} 0 0 0 0 {name=a}", syms)
            .unwrap_err()
            .contains("巢狀"));
        let nested = "C {e} 0 0 0 0 {}\n[\n".repeat(MAX_DEPTH + 2);
        assert!(SchView::parse(&nested, syms).is_err());
        let many = "C {dot.sym} 0 0 0 0 {}\n".repeat(MAX_INSTANCES + 1);
        assert!(SchView::parse(&many, syms)
            .unwrap_err()
            .contains("元件超過"));
        // 點數、文字只數個數擋不住：大 P 擺很多次、@x@x… 每個換成長屬性
        let poly = format!("P 4 40000 {}{{}}\n", "0 0 ".repeat(40000));
        let many_poly = "C {p.sym} 0 0 0 0 {}\n".repeat(MAX_POINTS / 40000 + 1);
        let e = SchView::parse(&many_poly, |_| Some(poly.clone())).unwrap_err();
        assert!(e.contains("點數超過"), "{e}");
        let blowup = format!("T {{{}}} 0 0 0 0 0.2 0.2 {{}}\n", "@x".repeat(1000));
        let inst = format!(
            "C {{t.sym}} 0 0 0 0 {{x={}}}\n",
            "a".repeat(MAX_TEXT / 1000 + 1)
        );
        let e = SchView::parse(&inst, |_| Some(blowup.clone())).unwrap_err();
        assert!(e.contains("文字超過"), "{e}");
        let huge = "N 0 0 1 1 {}\n".repeat(MAX_FILE / 13 + 1);
        assert!(SchView::parse(&huge, syms).unwrap_err().contains("太大"));
        // 符號檔壞掉：錯誤帶符號名
        let e = SchView::parse("C {bad.sym} 0 0 0 0 {}", |_| Some("L 4 {".into())).unwrap_err();
        assert!(e.starts_with("符號 bad.sym："), "{e}");

        // 一個正常檔切在每個位置都不 panic（多位元組字也切）
        let good = format!("{RES}N 0 0 1 1 {{lab=中文}}\nC {{res.sym}} 0 0 1 1 {{name=R1}}\n");
        for (k, _) in good.char_indices() {
            let _ = SchView::parse(&good[..k], syms);
        }
        assert!(SchView::parse("", syms).unwrap().bounds.is_none());
    }

    // mutation：端點落在別條導線中間不算連、接腳在導線中間不算連、同名標籤不併、交叉當成相連、
    // 標題框接腳算進去、網路名不用標籤 → 紅
    #[test]
    fn 網路_照_xschem_的連法() {
        let syms = |name: &str| match name {
            "lab.sym" => Some("K {type=label}\nB 5 -1 -1 1 1 {name=p}\n".to_string()),
            "title.sym" => Some("B 5 -1 -1 1 1 {name=t}\nL 4 0 0 100 0 {}\n".to_string()),
            _ => syms(name),
        };
        let sch = "N 0 0 100 0 {lab=A}
N 100 0 100 50 {lab=A}
N 50 -40 50 0 {}
N 0 100 100 100 {}
N 50 60 50 140 {}
C {res.sym} 200 0 0 0 {name=R1}
N 200 30 200 80 {}
C {lab.sym} 200 80 0 0 {name=l1 lab=OUT}
C {lab.sym} 100 30 0 0 {name=l2 lab=OUT}
N 300 0 340 40 {lab=#net9}
N 320 20 400 20 {}
C {title.sym} 0 0 0 0 {name=t1}
";
        let v = SchView::parse(sch, syms).unwrap();
        let name = |n: &Net| n.name.clone();
        let pins = |n: &Net| -> Vec<String> {
            n.pins
                .iter()
                .map(|&(i, k)| {
                    let i = &v.instances[i];
                    format!("{}.{}", i.name, i.pins[k].name)
                })
                .collect()
        };
        // 0,0 那條、端點接上的、端點落在中間的、經同名標籤 OUT 接到 R1 下面那條，都是同一網
        let a = &v.nets[v.net_at(50.0, -20.0, 1.0).unwrap()];
        assert_eq!(name(a), Some("OUT".into()));
        assert_eq!(
            a.wires,
            [
                [0.0, 0.0, 100.0, 0.0],
                [100.0, 0.0, 100.0, 50.0],
                [50.0, -40.0, 50.0, 0.0],
                [200.0, 30.0, 200.0, 80.0]
            ]
        );
        assert_eq!(pins(a), ["R1.M", "l1.p", "l2.p"]);
        assert_eq!(v.net_at(200.0, 60.0, 1.0), v.net_at(50.0, -20.0, 1.0));
        // 十字交叉沒有端點不算連
        let h = v.net_at(10.0, 100.0, 1.0).unwrap();
        let vv = v.net_at(50.0, 70.0, 1.0).unwrap();
        assert_ne!(h, vv);
        assert_eq!(v.nets[h].wires.len(), 1);
        assert_eq!(name(&v.nets[h]), None);
        // 斜線：別條的端點落在斜線中間也算；沒標籤用導線的 lab=
        let d = &v.nets[v.net_at(390.0, 20.0, 1.0).unwrap()];
        assert_eq!(d.wires.len(), 2);
        assert_eq!(name(d), Some("#net9".into()));
        // R1 上面那隻腳沒接東西、標題框的腳不算：不成網
        assert!(v
            .nets
            .iter()
            .all(|n| !pins(n).iter().any(|p| p == "R1.P" || p.starts_with("t1."))));
        assert_eq!(v.nets.len(), 4);
        // 離導線太遠、空白處
        assert_eq!(v.net_at(150.0, -100.0, 1.0), None);
        // 接腳碰接腳（兩個元件直接靠在一起）也算一網
        let v = SchView::parse(
            "C {res.sym} 0 0 0 0 {name=R1}\nC {res.sym} 0 60 0 0 {name=R2}\n",
            syms,
        )
        .unwrap();
        assert_eq!(v.nets.len(), 1);
        assert_eq!(v.nets[0].pins, [(0, 1), (1, 0)]);
    }

    // mutation：拿掉下限、或把腳位標籤算成元件 → 紅
    #[test]
    fn 縮小有底_腳位不算元件() {
        let b = Bounds {
            x1: 0.,
            y1: 0.,
            x2: 1000.,
            y2: 500.,
        };
        let part = |symbol: &str, label: Option<&str>| Instance {
            name: "a".into(),
            symbol: symbol.into(),
            params: vec![],
            bbox: b,
            pins: vec![],
            label: label.map(Into::into),
        };
        let mut v = SchView {
            bounds: Some(b),
            instances: vec![
                part("ipin.sym", Some("A")),
                part(PORT, None),
                part("nand.sym", None),
            ],
            ..Default::default()
        };
        assert_eq!(v.info(None, None), "1 個元件");
        let size = (400., 300.);
        let whole = Camera::fit(b, size.0, size.1);
        let mut c = whole;
        for _ in 0..50 {
            v.zoom(&mut c, 0.5, (100., 80.), size);
        }
        assert!((c.scale - whole.scale / 2.).abs() < 1e-9);
        v.zoom(&mut c, 4., (100., 80.), size);
        assert!((c.scale - whole.scale * 2.).abs() < 1e-9);
        v.instances.pop();
        v.nets.push(Net {
            name: None,
            wires: vec![],
            pins: vec![],
        });
        assert_eq!(v.info(None, None), "沒有元件，只有接線");
    }

    #[test]
    fn 縮放平移() {
        let b = Bounds {
            x1: -100.0,
            y1: 0.0,
            x2: 100.0,
            y2: 50.0,
        };
        let mut c = Camera::fit(b, 400.0, 400.0);
        assert!((c.scale - 1.9).abs() < 1e-9);
        assert_eq!(c.to_screen(0.0, 25.0), (200.0, 200.0));
        c.zoom_at(2.0, 300.0, 120.0);
        let (wx, wy) = c.to_world(300.0, 120.0);
        let (sx, sy) = c.to_screen(wx, wy);
        assert!((sx - 300.0).abs() < 1e-9 && (sy - 120.0).abs() < 1e-9);
        c.zoom_at(f64::NAN, 0.0, 0.0);
        c.zoom_at(1e30, 0.0, 0.0);
        assert_eq!(c.scale, MAX_SCALE);
        c.pan(5.0, -5.0);
        let (x, y) = c.to_screen(0.0, 0.0);
        c.pan(-5.0, 5.0);
        assert_eq!(c.to_screen(0.0, 0.0), (x - 5.0, y + 5.0));
        // 一點大的圖、畫面是 0 也不出 NaN
        let c = Camera::fit(
            Bounds {
                x1: 1.0,
                y1: 1.0,
                x2: 1.0,
                y2: 1.0,
            },
            0.0,
            0.0,
        );
        assert!(c.scale.is_finite() && c.ox.is_finite());
    }
}
