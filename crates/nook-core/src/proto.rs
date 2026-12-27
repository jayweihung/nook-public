//! 協定翻譯（#936）：波形裡的 UART／SPI／I2C 線翻成字。翻譯在後端算（`POST /api/v1/eda/decode`），
//! 這裡認線（照名字猜哪條是哪條）、把變化換成後端要的樣子、把回來的一格一格換成波形列。
//! 只給模擬機跑出來的和範例的波形用；使用者自己電腦上的檔不送（畫面那邊擋）。

use serde::Deserialize;
use serde_json::json;

use crate::api::{check_detail, Client, Result};
use crate::wave::{segs_of, Changes, Row, Scale, Seg, Val};

/// 一次最多送幾筆變化（後端的上限）
pub const MAX: usize = 200_000;

pub struct Proto {
    /// 送後端的名字
    pub id: &'static str,
    pub name: &'static str,
    /// 每條線：後端的名字、一定要有嗎、訊號常見的叫法
    pub lines: &'static [Line],
}

pub struct Line {
    pub id: &'static str,
    pub name: &'static str,
    pub need: bool,
    keys: &'static [&'static str],
}

const fn line(
    id: &'static str,
    name: &'static str,
    need: bool,
    keys: &'static [&'static str],
) -> Line {
    Line {
        id,
        name,
        need,
        keys,
    }
}

pub const PROTOS: [Proto; 3] = [
    Proto {
        id: "uart",
        name: "UART",
        lines: &[
            line("rx", "RX", false, &["rx", "rxd"]),
            line("tx", "TX", false, &["tx", "txd"]),
        ],
    },
    Proto {
        id: "spi",
        name: "SPI",
        lines: &[
            line("sck", "SCK", true, &["sck", "sclk", "spi_clk"]),
            line("mosi", "MOSI", false, &["mosi", "copi"]),
            line("miso", "MISO", false, &["miso", "cipo"]),
            line("cs", "CS", false, &["cs", "csn", "ncs", "ss", "ssn", "nss"]),
        ],
    },
    Proto {
        id: "i2c",
        name: "I2C",
        lines: &[
            line("scl", "SCL", true, &["scl"]),
            line("sda", "SDA", true, &["sda"]),
        ],
    },
];

/// 名字像不像這種線：整個一樣最好，再來是前後多了 `uart_`、`_o`、`_pin` 這種；越小越像
fn like(name: &str, keys: &[&str]) -> Option<usize> {
    let n = name.to_ascii_lowercase();
    if keys.contains(&n.as_str()) {
        return Some(0);
    }
    let mut parts: Vec<&str> = n.split('_').filter(|p| !p.is_empty()).collect();
    while parts.len() > 1
        && matches!(
            parts.last(),
            Some(&("i" | "o" | "io" | "in" | "out" | "n" | "b" | "pin" | "pad"))
        )
    {
        parts.pop();
    }
    while parts.len() > 1 && matches!(parts.first(), Some(&("i" | "o" | "io"))) {
        parts.remove(0);
    }
    let n = parts.join("_");
    keys.iter()
        .any(|k| n == *k || n.strip_suffix(k).is_some_and(|x| x.ends_with('_')))
        .then_some(n.len())
}

impl Proto {
    /// 照名字猜每條線是哪個訊號；`names` 只給一個位元的。一樣像的取前面那個（上層的排前面）
    pub fn guess<T: Copy>(&self, names: &[(T, &str)]) -> Vec<Option<T>> {
        (self.lines.iter())
            .map(|l| {
                (names.iter())
                    .filter_map(|(id, n)| Some((like(n, l.keys)?, *id)))
                    .min_by_key(|x| x.0)
                    .map(|x| x.1)
            })
            .collect()
    }

    /// 選的線夠不夠翻；不夠回一句說缺什麼
    pub fn missing(&self, on: &[bool]) -> Option<String> {
        let has = |i: usize| on.get(i).copied().unwrap_or(false);
        let lack: Vec<&str> = (self.lines.iter().enumerate())
            .filter(|(i, l)| l.need && !has(*i))
            .map(|(_, l)| l.name)
            .collect();
        if !lack.is_empty() {
            return Some(format!("還要選 {}", lack.join("、")));
        }
        // 沒有一定要的線（UART），或只選了時脈（SPI）：資料至少一條
        let data = (self.lines.iter().enumerate())
            .any(|(i, l)| has(i) && !matches!(l.id, "sck" | "scl" | "cs"));
        (!data).then(|| {
            match self.id {
                "uart" => "RX、TX 至少選一條",
                _ => "MOSI、MISO 至少選一條",
            }
            .into()
        })
    }
}

/// 翻譯的設定；沒給的由後端照預設
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Options {
    /// UART 每秒幾位元；不給就猜
    pub baud: Option<u32>,
    /// SPI 模式 0–3
    pub mode: u8,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Decoded {
    pub rows: Vec<Item>,
    pub baud: Option<f64>,
    /// baud 是猜的
    pub guessed: bool,
    pub note: Option<String>,
    /// 後面還有，只回了前 5000 格
    pub more: bool,
}

/// 翻出來的一格；時間是 ns
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Item {
    pub t0: f64,
    pub t1: f64,
    pub line: String,
    pub kind: String,
    pub text: String,
}

/// 一格一格排好、換成檔案時間的一列
struct Lane<'a> {
    name: String,
    /// (開始, 值, 字)；兩格中間的空白是空的字
    at: Vec<(u64, Val, &'a str)>,
}

impl Decoded {
    /// 一條線一列，照協定的線排
    fn lanes(&self, proto: &Proto, scale: Scale) -> Vec<Lane<'_>> {
        let t = |ns: f64| (ns / scale.ns()).round().max(0.) as u64;
        let mut out = Vec::new();
        for l in proto.lines {
            let mut items: Vec<&Item> = self.rows.iter().filter(|r| r.line == l.id).collect();
            items.sort_by(|a, b| a.t0.total_cmp(&b.t0));
            let mut at: Vec<(u64, Val, &str)> = Vec::new();
            for (i, r) in items.iter().enumerate() {
                let bad = r.kind == "error";
                let v = if bad {
                    Val::X
                } else {
                    Val::Text(r.text.clone())
                };
                at.push((t(r.t0), v, &r.text));
                // 至少一個時間單位寬，起始、停止這種一瞬間的才看得到
                let end = t(r.t1).max(t(r.t0) + 1);
                if items.get(i + 1).is_none_or(|n| t(n.t0) > end) {
                    at.push((end, Val::Text(String::new()), ""));
                }
            }
            if !at.is_empty() {
                out.push(Lane {
                    name: format!("{} 翻譯", l.name),
                    at,
                });
            }
        }
        out
    }

    /// 有幾列
    pub fn count(&self, proto: &Proto) -> usize {
        (proto.lines.iter())
            .filter(|l| self.rows.iter().any(|r| r.line == l.id))
            .count()
    }

    /// 接在波形下面的列：跟訊號列同一段時間、同樣寬。錯的格子畫成紅的，字在游標停上去時看得到
    pub fn view(
        &self,
        proto: &Proto,
        scale: Scale,
        win: (u64, u64),
        px: u32,
        cursor: Option<u64>,
    ) -> Vec<Row> {
        (self.lanes(proto, scale).into_iter())
            .map(|l| {
                let value = cursor
                    .and_then(|c| l.at[..l.at.partition_point(|a| a.0 <= c)].last())
                    .map(|a| a.2.to_owned())
                    .filter(|s| !s.is_empty());
                let segs = segs_of(l.at.len(), |i| l.at[i].0, |i| l.at[i].1.clone(), win, px);
                Row {
                    name: l.name,
                    // 不是一位元：太窄時畫成一塊
                    width: 8,
                    value,
                    segs: (segs.into_iter())
                        .filter(|s: &Seg| s.v != Val::Text(String::new()))
                        .collect(),
                }
            })
            .collect()
    }

    /// 翻完那行字：幾格、鮑率、為什麼翻不出來。`cut` 是變化太多、只送到哪個時間
    pub fn say(&self, cut: Option<&str>) -> String {
        let bad = self.rows.iter().filter(|r| r.kind == "error").count();
        let mut v = vec![match (self.rows.len(), &self.note) {
            (0, Some(n)) => n.clone(),
            (0, None) => "這段沒有翻出東西".into(),
            (n, _) => format!("翻出 {n} 格"),
        }];
        if bad > 0 {
            v.push(format!("{bad} 格有錯（紅的，游標停上去看原因）"));
        }
        if let Some(b) = self.baud.filter(|_| !self.rows.is_empty()) {
            let g = if self.guessed { "（猜的）" } else { "" };
            v.push(format!("每秒 {} 位元{g}", b.round()));
        }
        if let (Some(n), false) = (&self.note, self.rows.is_empty()) {
            v.push(n.clone());
        }
        if let Some(c) = cut {
            v.push(format!("變化太多，只翻到 {c}"));
        }
        if self.more {
            v.push("只列前面這些".into());
        }
        v.join(" · ")
    }
}

/// 送出去的內容。值 0、1，不確定的是 null
fn body(proto: &Proto, lines: &[(usize, usize)], ch: &Changes, o: Options) -> serde_json::Value {
    let signals: serde_json::Map<String, serde_json::Value> = (lines.iter())
        .filter_map(|&(l, i)| Some((proto.lines.get(l)?.id.to_owned(), json!(ch.sigs.get(i)?))))
        .collect();
    let options = match proto.id {
        "uart" => o.baud.map_or(json!({}), |b| json!({ "baud": b })),
        "spi" => json!({ "mode": o.mode }),
        _ => json!({}),
    };
    json!({ "proto": proto.id, "signals": signals, "end": ch.end, "options": options })
}

impl Client {
    /// `lines` 是（協定的第幾條線，`ch.sigs` 的第幾條）
    pub fn eda_decode(
        &self,
        proto: &Proto,
        lines: &[(usize, usize)],
        ch: &Changes,
        o: Options,
    ) -> Result<Decoded> {
        let b = body(proto, lines, ch, o);
        Ok(check_detail(self.post("/api/v1/eda/decode", &b)?)?
            .body_mut()
            .read_json()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: Scale = Scale { factor: 1, exp: -9 };

    // mutation：tx_busy 當成 TX、有更像的不選、前後綴沒拿掉 → 紅
    #[test]
    fn 照名字猜線() {
        let [uart, spi, i2c] = &PROTOS;
        let names = [
            (1, "clk"),
            (2, "tx_busy"),
            (3, "uart_tx_o"),
            (4, "i_uart_rx"),
            (5, "tx"),
            (6, "matrix"),
        ];
        assert_eq!(uart.guess(&names), [Some(4), Some(5)]);
        let names = [(1, "spi_sclk"), (2, "o_MOSI"), (3, "cs_n"), (4, "access")];
        assert_eq!(spi.guess(&names), [Some(1), Some(2), None, Some(3)]);
        assert_eq!(
            i2c.guess(&[(1, "scl_pad"), (2, "sda_i")]),
            [Some(1), Some(2)]
        );
    }

    #[test]
    fn 線不夠先說() {
        let [uart, spi, i2c] = &PROTOS;
        assert_eq!(
            uart.missing(&[false, false]).as_deref(),
            Some("RX、TX 至少選一條")
        );
        assert_eq!(uart.missing(&[false, true]), None);
        assert_eq!(
            spi.missing(&[false, true, false, true]).as_deref(),
            Some("還要選 SCK")
        );
        assert_eq!(
            spi.missing(&[true, false, false, true]).as_deref(),
            Some("MOSI、MISO 至少選一條")
        );
        assert_eq!(spi.missing(&[true, false, true, false]), None);
        assert_eq!(
            i2c.missing(&[false, false]).as_deref(),
            Some("還要選 SCL、SDA")
        );
    }

    #[test]
    fn 送出去的樣子() {
        let ch = Changes {
            sigs: vec![vec![(0., Some(1)), (10., None)]],
            end: 40.,
            cut: false,
        };
        let o = Options {
            baud: Some(9600),
            mode: 3,
        };
        assert_eq!(
            body(&PROTOS[0], &[(1, 0)], &ch, o),
            json!({"proto": "uart", "signals": {"tx": [[0.0, 1], [10.0, null]]}, "end": 40.0, "options": {"baud": 9600}})
        );
        assert_eq!(
            body(&PROTOS[0], &[(0, 0)], &ch, Options::default())["options"],
            json!({})
        );
        assert_eq!(
            body(&PROTOS[1], &[(0, 0)], &ch, o)["options"],
            json!({"mode": 3})
        );
    }

    // mutation：空白沒留、錯的沒變紅、單位沒換、相連的兩格算成太密 → 紅
    #[test]
    fn 翻出來的變成波形列() {
        let d: Decoded = serde_json::from_value(json!({
            "rows": [
                {"t0": 10, "t1": 20, "line": "rx", "kind": "data", "value": 72, "text": "H"},
                {"t0": 20, "t1": 30, "line": "rx", "kind": "data", "value": 105, "text": "i"},
                {"t0": 40, "t1": 50.0, "line": "rx", "kind": "error", "value": null, "text": "停止位元不是 1"}
            ],
            "baud": 9600, "guessed": true, "note": null, "more": false
        }))
        .unwrap();
        assert_eq!(d.count(&PROTOS[0]), 1);
        // 檔案一格是 500 ps：時間變兩倍
        let half = Scale {
            factor: 500,
            exp: -12,
        };
        let r = &d.view(&PROTOS[0], half, (0, 120), 600, Some(90))[0];
        let seg = |t0, t1, v| Seg { t0, t1, v };
        assert_eq!(r.name, "RX 翻譯");
        assert_eq!(
            r.segs,
            [
                seg(20, 40, Val::Text("H".into())),
                seg(40, 60, Val::Text("i".into())),
                seg(80, 100, Val::X)
            ]
        );
        assert_eq!(r.value.as_deref(), Some("停止位元不是 1"));
        // 空白處沒有值
        assert_eq!(
            d.view(&PROTOS[0], NS, (0, 60), 600, Some(35))[0].value,
            None
        );
        assert_eq!(
            d.say(Some("1 ms")),
            "翻出 3 格 · 1 格有錯（紅的，游標停上去看原因） · 每秒 9600 位元（猜的） · 變化太多，只翻到 1 ms"
        );
        let none = Decoded {
            note: Some("找不到起始位元".into()),
            ..Default::default()
        };
        assert_eq!(none.say(None), "找不到起始位元");
    }
}
