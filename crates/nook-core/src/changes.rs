//! 「這版改了什麼」（#758，學 qt-app 和 Herdr App）：根目錄 CHANGES.md 編進 App，更新後第一次打開列出
//! 上次打開到這版之間的每一版；設定頁「改動紀錄」列這版以前的全部。電腦版、手機版用同一份、同一套算法。

use serde::Serialize;

/// 編進 App 的那份（不用網路就看得到）
pub const ALL: &str = include_str!("../../../CHANGES.md");

/// 更新後一次最多列幾版（很久沒開時不要一長串）
const MAX_SHOWN: usize = 5;

/// CHANGES.md 的一版：`## 0.1.<build>（日期）` 底下的 `- …`
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Version {
    pub build: u32,
    pub date: String,
    pub items: Vec<String>,
}

impl Version {
    pub fn name(&self) -> String {
        format!("0.1.{}", self.build)
    }
}

/// 解析；格式不對的行回錯（測試和出版前檢查用，App 用 [`parse`]）
pub fn check(md: &str) -> Result<Vec<Version>, String> {
    let mut out: Vec<Version> = Vec::new();
    let mut comment = false;
    for (i, line) in md.lines().enumerate() {
        let l = line.trim_end();
        if comment {
            comment = !l.contains("-->");
            continue;
        }
        if l.starts_with("<!--") {
            comment = !l.contains("-->");
            continue;
        }
        let bad = |why: &str| Err(format!("CHANGES.md 第 {} 行{why}：{l}", i + 1));
        if let Some(h) = l.strip_prefix("## ") {
            let Some((build, date)) = heading(h) else {
                return bad("的標題要寫成「## 0.1.N（YYYY-MM-DD）」");
            };
            if let Some(prev) = out.last() {
                if build >= prev.build {
                    return bad("的版號要比上面那版小（新的寫在最上面）");
                }
                if prev.items.is_empty() {
                    return Err(format!("CHANGES.md 的 {} 沒有任何一條", prev.name()));
                }
            }
            out.push(Version {
                build,
                date,
                items: Vec::new(),
            });
        } else if let Some(item) = l.strip_prefix("- ") {
            match out.last_mut() {
                Some(v) if !item.trim().is_empty() => v.items.push(item.trim().to_string()),
                Some(_) => return bad("是空的一條"),
                None => return bad("在第一個版本標題上面"),
            }
        } else if !l.is_empty() && !out.is_empty() {
            return bad("不是「- 」開頭的一條");
        } else if !l.is_empty() && !l.starts_with("# ") {
            return bad("看不懂（標題上面只能有「# 」大標和 <!-- --> 說明）");
        }
    }
    match out.last() {
        Some(v) if v.items.is_empty() => Err(format!("CHANGES.md 的 {} 沒有任何一條", v.name())),
        None => Err("CHANGES.md 沒有任何版本".into()),
        _ => Ok(out),
    }
}

/// 解析編進來的那份；格式不對就當沒有（測試會擋，不會出版到這裡）
pub fn parse(md: &str) -> Vec<Version> {
    check(md).unwrap_or_default()
}

/// 這個平台看的：「手機：」「手機版…」開頭的電腦版不列、「電腦版…」開頭的手機不列，整版都不是這邊的就拿掉
pub fn parse_for(md: &str, phone: bool) -> Vec<Version> {
    let other: &[&str] = if phone {
        &["電腦版"]
    } else {
        &["手機：", "手機版"]
    };
    parse(md)
        .into_iter()
        .filter_map(|mut v| {
            v.items.retain(|s| !other.iter().any(|o| s.starts_with(o)));
            (!v.items.is_empty()).then_some(v)
        })
        .collect()
}

fn heading(h: &str) -> Option<(u32, String)> {
    let (v, rest) = h.split_once('（')?;
    let date = rest.strip_suffix('）')?;
    let build = v.trim().strip_prefix("0.1.")?.parse().ok()?;
    let d: Vec<&str> = date.split('-').collect();
    let ok = d.len() == 3
        && [4, 2, 2]
            .iter()
            .zip(&d)
            .all(|(n, s)| s.len() == *n && s.bytes().all(|b| b.is_ascii_digit()));
    ok.then(|| (build, date.to_string()))
}

/// 這版（`now`）的說明：版號不大於它的最新一版（設定頁「這版改了什麼」）
pub fn current(all: &[Version], now: u32) -> Option<&Version> {
    all.iter().find(|v| v.build <= now)
}

/// 設定頁「改動紀錄」：這版（含）以前的每一版，新的在前
pub fn history(all: &[Version], now: u32) -> Vec<Version> {
    all.iter().filter(|v| v.build <= now).cloned().collect()
}

/// 打開 App 時要不要列「這版改了什麼」：上次打開的版本 `seen`（沒記過是 None）到這版之間的每一版，新的在前，最多 5 版。
/// 沒記過：用過（登入過）的是剛裝上有這功能的版本，列這版的；沒用過是剛裝好，不列。同版、降版不列。
/// 呼叫端列完（或沒東西列）就把 `seen` 記成 `now`。
pub fn whats_new(all: &[Version], seen: Option<u32>, used_before: bool, now: u32) -> Vec<Version> {
    let shown: Vec<Version> = match seen {
        Some(s) => all
            .iter()
            .filter(|v| s < v.build && v.build <= now)
            .cloned()
            .collect(),
        None if used_before => current(all, now).cloned().into_iter().collect(),
        None => Vec::new(),
    };
    shown.into_iter().take(MAX_SHOWN).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MD: &str = "# 改動紀錄\n\n<!--\n說明\n- 這行在說明裡\n-->\n\n## 0.1.12（2026-12-20）\n- 新的\n- 第二條\n\n## 0.1.9（2026-12-19）\n- 舊的\n\n## 0.1.3（2026-12-01）\n- 最舊\n";

    #[test]
    fn 解析版本和每一條_說明區略過() {
        let v = check(MD).unwrap();
        assert_eq!(v.len(), 3);
        assert_eq!(
            v[0],
            Version {
                build: 12,
                date: "2026-12-20".into(),
                items: vec!["新的".into(), "第二條".into()]
            }
        );
        assert_eq!(v[2].name(), "0.1.3");
    }

    #[test]
    fn 格式不對回錯() {
        for (md, word) in [
            (
                "## 0.1.5（2026-12-20）\n- a\n## 0.1.7（2026-12-21）\n- b\n",
                "比上面那版小",
            ),
            (
                "## 0.1.5（2026-12-20）\n## 0.1.4（2026-12-20）\n- b\n",
                "沒有任何一條",
            ),
            ("## 0.1.5（2026-12-20）\n", "沒有任何一條"),
            ("## 0.1.5 2026-12-20\n- a\n", "標題要寫成"),
            ("## 0.1.5（12/20）\n- a\n", "標題要寫成"),
            ("## 0.1.5（2026-12-20）\n隨便寫\n", "不是「- 」開頭"),
            ("- a\n## 0.1.5（2026-12-20）\n- a\n", "第一個版本標題上面"),
            ("", "沒有任何版本"),
        ] {
            let e = check(md).unwrap_err();
            assert!(e.contains(word), "{md:?} → {e}");
        }
        assert!(parse("亂寫").is_empty());
    }

    #[test]
    fn 打開時列上次到這版之間的() {
        let all = parse(MD);
        let b = |v: Vec<Version>| v.iter().map(|v| v.build).collect::<Vec<_>>();
        assert_eq!(b(whats_new(&all, Some(3), true, 12)), [12, 9]);
        assert_eq!(b(whats_new(&all, Some(9), true, 11)), Vec::<u32>::new()); // 10、11 沒寫說明
        assert_eq!(b(whats_new(&all, Some(10), true, 13)), [12]);
        assert_eq!(b(whats_new(&all, Some(12), true, 12)), Vec::<u32>::new()); // 同版
        assert_eq!(b(whats_new(&all, Some(12), true, 9)), Vec::<u32>::new()); // 降版
        assert_eq!(b(whats_new(&all, None, false, 12)), Vec::<u32>::new()); // 剛裝好
        assert_eq!(b(whats_new(&all, None, true, 11)), [9]); // 用過、第一次有這功能：列這版的
        assert_eq!(current(&all, 2), None);
        assert_eq!(b(history(&all, 11)), [9, 3]);
        let many: Vec<Version> = (1..=9)
            .rev()
            .map(|n| Version {
                build: n,
                date: String::new(),
                items: vec![],
            })
            .collect();
        assert_eq!(b(whats_new(&many, Some(0), true, 9)), [9, 8, 7, 6, 5]);
    }

    #[test]
    fn 分平台_另一邊的不列() {
        let md = "## 0.1.5（2026-12-20）\n- 手機：甲\n- 都有\n- 電腦版：乙\n- 手機版也有晶片頁了\n- 電腦版晶片頁拉窄不擠\n## 0.1.4（2026-12-19）\n- 手機：只有手機\n";
        let items = |v: Vec<Version>| {
            v.into_iter()
                .map(|v| (v.build, v.items))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            items(parse_for(md, false)),
            [(
                5,
                vec![
                    "都有".to_string(),
                    "電腦版：乙".into(),
                    "電腦版晶片頁拉窄不擠".into()
                ]
            )]
        );
        assert_eq!(
            items(parse_for(md, true)),
            [
                (
                    5,
                    vec![
                        "手機：甲".to_string(),
                        "都有".into(),
                        "手機版也有晶片頁了".into()
                    ]
                ),
                (4, vec!["手機：只有手機".into()])
            ]
        );
    }

    #[test]
    fn 編進來的_changes_md_格式對() {
        let v = check(ALL).unwrap_or_else(|e| panic!("{e}"));
        assert!(!v.is_empty());
    }
}
