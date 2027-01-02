//! 同時放出去幾筆讀取（課 chip-pcie-01）：一筆要等來回那麼久才回來，只放一筆，線大半時間是空的。
//! 上圖是放幾筆、每秒拿到多少；下圖是一段時間裡線上有沒有東西在送。
use super::inference::{index, saved, seen};
use super::*;

/// 名字、單向每秒幾 GB（扣掉編碼、還沒扣每包的額外位元組）
const LINK: [(&str, f64); 4] = [
    ("3 代 x8", 7.88),
    ("3 代 x16", 15.75),
    ("4 代 x16", 31.5),
    ("5 代 x16", 63.0),
];
/// 從送出讀取到資料開始回來（ns）
const WAIT: [u32; 3] = [300, 550, 1000];
/// 一筆讀幾個位元組
const SIZE: [u32; 4] = [64, 256, 1024, 4096];
const OPEN: [u32; 9] = [1, 2, 4, 8, 16, 32, 64, 128, 256];
/// 回來的資料一包最多 256 位元組，每包多 20 位元組的頭尾
const PACK: u32 = 256;
const EXTRA: u32 = 20;

const SIDE: f64 = 10.0;
const HEAD: f64 = 44.0;
const ROW: f64 = 22.0;
const PLOT: f64 = 150.0;
const LANE: f64 = 26.0;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Inflight {
    link: usize,
    wait: usize,
    size: usize,
    open: usize,
    /// 換之前每秒拿到幾 GB
    last: Option<f64>,
}

impl Inflight {
    pub(super) fn new(params: &Value) -> Self {
        let pick = |key: &str, list: &[u32], default: usize| {
            let v = params[key].as_u64();
            (list.iter().position(|n| v == Some(u64::from(*n)))).unwrap_or(default)
        };
        let link = ["3x8", "3x16", "4x16", "5x16"].iter();
        Self {
            link: (link.clone().position(|s| params["link"] == **s)).unwrap_or(0),
            wait: pick("wait", &WAIT, 1),
            size: pick("size", &SIZE, 1),
            open: pick("open", &OPEN, 0),
            last: None,
        }
    }

    /// 一筆的資料在線上要送多久（ns），連頭尾。GB/s 就是每 ns 幾個位元組
    fn send(&self) -> f64 {
        let s = SIZE[self.size];
        f64::from(s + EXTRA * s.div_ceil(PACK)) / LINK[self.link].1
    }

    /// 一筆從送出到收完（ns），線沒人搶的時候
    fn round(&self) -> f64 {
        f64::from(WAIT[self.wait]) + self.send()
    }

    /// 線全滿的時候，每秒拿到幾 GB 真的資料
    fn cap(&self) -> f64 {
        f64::from(SIZE[self.size]) / self.send()
    }

    /// 同時放 n 筆，每秒拿到幾 GB
    fn rate(&self, n: u32) -> f64 {
        (f64::from(n * SIZE[self.size]) / self.round()).min(self.cap())
    }

    /// 要放幾筆線才會滿
    fn enough(&self) -> u32 {
        (self.round() / self.send() - 1e-9).ceil() as u32
    }

    fn now(&self) -> f64 {
        self.rate(OPEN[self.open])
    }

    fn full(&self) -> bool {
        OPEN[self.open] >= self.enough()
    }

    fn headline(&self) -> String {
        let used = self.now() / self.cap() * 100.0;
        if self.full() {
            format!("每秒 {} GB，線滿了", num(self.now(), 2))
        } else {
            format!(
                "每秒 {} GB，線有 {:.0} % 空著",
                num(self.now(), 2),
                100.0 - used
            )
        }
    }

    fn lines(&self) -> Vec<Line> {
        let now = self.now();
        let moved = match self.last {
            Some(was) if (now - was).abs() < 0.005 => "（沒變）".into(),
            Some(was) => format!("（變 {} 倍）", num(now / was, 2)),
            None => String::new(),
        };
        let good = self.cap() / LINK[self.link].1 * 100.0;
        vec![
            line("結果", self.headline(), Tone::Plain),
            line(
                "每秒拿到",
                format!("{} GB{moved}", num(now, 2)),
                Tone::Plain,
            ),
            line(
                "一筆來回",
                format!(
                    "{} ns，其中在線上送 {} ns",
                    commas(self.round().round() as u64),
                    num(self.send(), 1)
                ),
                Tone::Plain,
            ),
            line("線上真的是資料的", format!("{good:.0} %"), Tone::Plain),
            line(
                "要塞滿這條線",
                format!("同時 {} 筆", commas(self.enough())),
                Tone::Plain,
            ),
        ]
    }

    /// 下圖畫多長（ns）：兩次來回
    fn span(&self) -> f64 {
        2.0 * self.round()
    }

    /// 線上在送資料的每一段（起點、終點，ns）：每一格拿到資料就馬上再要一筆
    fn traffic(&self) -> Vec<(f64, f64)> {
        let (wait, send) = (f64::from(WAIT[self.wait]), self.send());
        // 每一格什麼時候可以再放一筆；一開始全部一起放
        let mut free = vec![0.0; OPEN[self.open] as usize];
        let (mut line, mut at, mut out) = (0.0f64, 0, vec![]);
        loop {
            let from = (free[at] + wait).max(line);
            if from >= self.span() {
                return out;
            }
            line = from + send;
            free[at] = line;
            at = (at + 1) % free.len();
            out.push((from, line.min(self.span())));
        }
    }
}

impl Panel for Inflight {
    fn parts(&self) -> Vec<Part> {
        let pick = |key: &str, label: &str, options: Vec<String>, at| Knob::Pick {
            key: key.into(),
            label: label.into(),
            options,
            at,
        };
        let list =
            |v: &[u32], tail: &str| v.iter().map(|n| format!("{}{tail}", commas(*n))).collect();
        vec![Part {
            knobs: vec![
                pick("open", "同時放出去幾筆", list(&OPEN, ""), self.open),
                pick("size", "一筆讀幾個位元組", list(&SIZE, ""), self.size),
                pick("wait", "等多久才開始回來", list(&WAIT, " ns"), self.wait),
                pick(
                    "link",
                    "哪一種線",
                    LINK.iter().map(|l| l.0.to_string()).collect(),
                    self.link,
                ),
            ],
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, _: f64) -> f64 {
        HEAD + ROW + PLOT + ROW + ROW + 8.0 + ROW + LANE + ROW + 4.0
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let bar = mix(c.c.bg, c.c.accent, 0.18);
        fill(&mut out, SIDE, 4.0, w - 2.0 * SIDE, HEAD - 4.0, bar);
        let mid = 4.0 + (HEAD - 4.0) / 2.0;
        text(
            &mut out,
            self.headline(),
            w / 2.0,
            mid,
            c.c.fg,
            TextAlign::Center,
        );

        // 放幾筆、拿到多少
        let (left, right, top) = (SIDE + 34.0, w - SIDE - 14.0, HEAD + ROW);
        let floor = top + PLOT;
        // 線的上限畫在八成五高，上面留給字
        let high = self.cap() / 0.85;
        let px = |i: f64| left + (right - left) * i / (OPEN.len() - 1) as f64;
        let py = |v: f64| floor - v / high * PLOT;
        let y = HEAD + ROW / 2.0;
        text(
            &mut out,
            "每秒拿到幾 GB",
            SIDE,
            y,
            c.c.muted,
            TextAlign::Left,
        );
        segment(&mut out, (left, top), (left, floor), c.c.line, 1.0, false);
        segment(
            &mut out,
            (left, floor),
            (right, floor),
            c.c.line,
            1.0,
            false,
        );
        let cap = py(self.cap());
        segment(&mut out, (left, cap), (right, cap), c.c.muted, 1.0, true);
        let said = format!("線滿了：{}", num(self.cap(), 2));
        text(
            &mut out,
            said,
            left + 6.0,
            cap - 11.0,
            c.c.muted,
            TextAlign::Left,
        );
        text(
            &mut out,
            "0",
            left - 6.0,
            floor,
            c.c.muted,
            TextAlign::Right,
        );
        // 橫軸每格兩倍，一格裡再切細，彎的地方才準
        let fine: Vec<(f64, f64)> = (0..=(OPEN.len() - 1) * 16)
            .map(|k| {
                let i = k as f64 / 16.0;
                let n = 2f64.powf(i);
                let v = (n * f64::from(SIZE[self.size]) / self.round()).min(self.cap());
                (px(i), py(v))
            })
            .collect();
        for p in fine.windows(2) {
            segment(&mut out, p[0], p[1], c.c.accent, 2.0, false);
        }
        for (i, n) in OPEN.iter().enumerate() {
            let ink = if i == self.open { c.c.fg } else { c.c.muted };
            let y = floor + ROW / 2.0;
            text(
                &mut out,
                n.to_string(),
                px(i as f64),
                y,
                ink,
                TextAlign::Center,
            );
        }
        dot_at(&mut out, px(self.open as f64), py(self.now()), 5.0, c.c.fg);
        let y = floor + ROW * 1.5;
        text(
            &mut out,
            "同時放出去幾筆（每格兩倍）",
            w / 2.0,
            y,
            c.c.muted,
            TextAlign::Center,
        );

        // 線上有沒有東西
        let lane = floor + 2.0 * ROW + 8.0;
        let y = lane + ROW / 2.0;
        text(
            &mut out,
            "這條線：有顏色是在送資料",
            SIDE,
            y,
            c.c.muted,
            TextAlign::Left,
        );
        let (from, to, y) = (SIDE, w - SIDE, lane + ROW);
        fill(
            &mut out,
            from,
            y,
            to - from,
            LANE,
            mix(c.c.bg, c.c.muted, 0.2),
        );
        let s = (to - from) / self.span();
        let busy = mix(c.c.bg, c.c.accent, 0.8);
        // 連在一起的合成一塊：幾千包一包一塊畫不動，也看不出差別
        let mut run: Option<(f64, f64)> = None;
        for (a, b) in self.traffic() {
            match &mut run {
                Some(r) if a - r.1 < 1e-6 => r.1 = b,
                _ => {
                    if let Some((a, b)) = run.replace((a, b)) {
                        fill(&mut out, from + a * s, y, (b - a) * s, LANE, busy);
                    }
                }
            }
        }
        if let Some((a, b)) = run {
            fill(&mut out, from + a * s, y, (b - a) * s, LANE, busy);
        }
        let y = y + LANE + ROW / 2.0;
        text(&mut out, "0", from, y, c.c.muted, TextAlign::Left);
        let said = format!("{} ns", commas(self.span().round() as u64));
        text(&mut out, said, to, y, c.c.muted, TextAlign::Right);
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        let before = self.clone();
        match key {
            "open" => self.open = index(v, OPEN.len() - 1),
            "size" => self.size = index(v, SIZE.len() - 1),
            "wait" => self.wait = index(v, WAIT.len() - 1),
            "link" => self.link = index(v, LINK.len() - 1),
            _ => {}
        }
        if *self != before {
            self.last = Some(before.now());
        }
    }

    fn save(&self) -> Value {
        json!({"link": self.link, "wait": self.wait, "size": self.size, "open": self.open})
    }

    fn load(&mut self, v: &Value) {
        self.link = saved(v, "link", self.link, LINK.len() - 1);
        self.wait = saved(v, "wait", self.wait, WAIT.len() - 1);
        self.size = saved(v, "size", self.size, SIZE.len() - 1);
        self.open = saved(v, "open", self.open, OPEN.len() - 1);
        self.last = None;
    }

    fn seen(&self) -> Vec<String> {
        seen(
            format!(
                "PCIe {}、等 {} ns、一筆 {} 位元組、同時放 {} 筆",
                LINK[self.link].0, WAIT[self.wait], SIZE[self.size], OPEN[self.open]
            ),
            self.parts(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    fn at(link: &str, wait: u32, size: u32, open: u32) -> Inflight {
        Inflight::new(&json!({"link": link, "wait": wait, "size": size, "open": open}))
    }

    // mutation：頭尾沒算、來回漏掉送的時間、上限沒擋、塞滿要幾筆少一筆 → 紅
    #[test]
    fn 速率跟手算的一樣() {
        // 64 位元組一包是 84：效率 76 %；256 是 276：93 %；4,096 切成 16 包
        for (size, wire) in [(64, 84.0), (256, 276.0), (1024, 1104.0), (4096, 4416.0)] {
            let s = at("3x8", 550, size, 1);
            assert!((s.send() - wire / 7.88).abs() < 1e-9, "{size}");
            let one = f64::from(size) / (550.0 + wire / 7.88);
            assert!((s.now() - one).abs() < 1e-9, "{size}");
        }
        let s = at("3x8", 550, 64, 256);
        assert!((s.now() - 7.88 * 64.0 / 84.0).abs() < 1e-9);
        // (550 + 10.66) ÷ 10.66 = 52.6
        assert_eq!(s.enough(), 53);
        assert!(s.rate(52) < s.cap() && s.rate(53) == s.cap());
        // 4 倍快的線，要放的也差不多 4 倍
        assert_eq!(at("4x16", 550, 64, 1).enough(), 208);
    }

    // mutation：下圖的資料疊在一起、線忙的比例跟上圖的速率對不上 → 紅
    #[test]
    fn 線上忙多久_跟速率對得上() {
        for link in ["3x8", "3x16", "4x16", "5x16"] {
            for wait in WAIT {
                for size in SIZE {
                    for open in OPEN {
                        let s = at(link, wait, size, open);
                        let t = s.traffic();
                        assert!(t.windows(2).all(|p| p[1].0 >= p[0].1 - 1e-6));
                        // 第一筆回來以後，一次來回的時間裡線忙幾成
                        let (a, b) = (f64::from(wait), f64::from(wait) + s.round());
                        let busy: f64 = (t.iter())
                            .map(|&(x, y)| (y.min(b) - x.max(a)).max(0.0))
                            .sum();
                        let (got, want) = (busy / s.round(), s.now() / s.cap());
                        assert!((got - want).abs() < 1e-6, "{s:?} {got} {want}");
                    }
                }
            }
        }
    }

    fn values(m: &Math) -> Vec<String> {
        m.parts()[0].lines.iter().map(|l| l.value.clone()).collect()
    }

    // mutation：沒寫變幾倍、重開掉選擇、收了清單外的值 → 紅
    #[test]
    fn 換了寫變幾倍_重開接回() {
        let fresh = || Math::new("inflight", &json!({})).unwrap();
        let mut m = fresh();
        assert_eq!(
            values(&m),
            [
                "每秒 0.44 GB，線有 94 % 空著",
                "0.44 GB",
                "585 ns，其中在線上送 35 ns",
                "93 %",
                "同時 17 筆"
            ]
        );
        m.set("open", 3.0);
        assert_eq!(values(&m)[1], "3.5 GB（變 8 倍）");
        m.set("open", 5.0);
        assert_eq!(values(&m)[0], "每秒 7.31 GB，線滿了");
        m.set("open", 8.0);
        assert_eq!(values(&m)[1], "7.31 GB（沒變）");
        super::super::tests::clean(&m, 1);
        m.set("wait", 2.0);
        m.set("size", 3.0);
        m.set("link", 3.0);
        super::super::tests::clean(&m, 1);
        let seen = m.seen();
        assert_eq!(
            seen[0],
            "PCIe 5 代 x16、等 1000 ns、一筆 4096 位元組、同時放 256 筆"
        );
        let mut again = fresh();
        again.load(&m.save());
        assert_eq!(again.save(), m.save());
        assert_eq!(again.seen()[0], seen[0]);
        let odd = json!({"link": "6x16", "wait": 551, "size": "64", "open": 3});
        assert_eq!(Inflight::new(&odd), Inflight::new(&json!({})));
    }

    // mutation：字出界或疊在一起、資料畫出線外 → 紅
    #[test]
    fn 畫在畫面裡() {
        for w in [328.0, 640.0, 800.0] {
            for (link, wait, size, open) in [
                ("3x8", 550, 256, 1),
                ("5x16", 1000, 64, 256),
                ("3x8", 300, 4096, 256),
                ("4x16", 1000, 4096, 16),
            ] {
                let s = at(link, wait, size, open);
                let h = s.height(0, w);
                let out = s.prims(0, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                super::super::tests::apart(&out, w, h);
                for p in &out {
                    if let Prim::Rect {
                        x, y, w: bw, h: bh, ..
                    } = p
                    {
                        assert!(
                            *x >= SIDE - 1e-6 && x + bw <= w - SIDE + 1e-6,
                            "{x} {bw} {w}"
                        );
                        assert!(y + bh <= h, "{y} {bh} {h}");
                    }
                }
            }
        }
    }

    /// 看樣子：NOOK_INFLIGHT_SVG=<資料夾> cargo test -p nook-draw 畫同時幾筆樣張 -- --ignored
    #[test]
    #[ignore]
    fn 畫同時幾筆樣張() {
        let Some(dir) = std::env::var_os("NOOK_INFLIGHT_SVG") else {
            return;
        };
        for (name, s, w) in [
            ("dark-wide", at("3x8", 550, 256, 4), 720.0),
            ("dark-narrow", at("4x16", 1000, 64, 256), 328.0),
            ("light-wide", at("5x16", 550, 4096, 16), 720.0),
            ("light-narrow", at("3x8", 550, 256, 1), 328.0),
        ] {
            super::super::tests::sample(&dir, name, &s, w);
        }
    }
}
