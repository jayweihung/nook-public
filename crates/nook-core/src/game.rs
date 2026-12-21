//! 遊戲老師的隊伍、收集（同網頁 GamePanels；後端 GET /tutor/game/{game}、PUT …/progress）。
//! 表是遊戲學院編纂寫在 wiki 的，進度是他自己存的；名字對不上表的後端會擋（422 照原話）。

use serde::{Deserialize, Serialize};

use crate::api::{check_detail, Client, Result};
use crate::classroom::{stopped_words, url_seg};

/// 遊戲老師（課綱裡的 tutor）和他教的那款遊戲；目前只有一款
pub const TUTOR: &str = "game";
pub const GAME: &str = "ot2";
/// 隊伍最多幾個人
pub const PARTY: usize = 4;
pub const PARTY_HEAD: &str = "我的隊伍";
pub const PARTY_HELP: &str =
    "選四個人和他們的主職業、副職業。存起來之後，老師的出發卡和回答卡關都照這支隊伍講。";
pub const SAVE_LABEL: &str = "存起來";
pub const SAVED: &str = "存好了，老師下一堂會照這支隊伍講。";
pub const NEAR_LABEL: &str = "只看這附近";
pub const NO_SUB: &str = "（沒有副職業）";

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Char {
    pub name: String,
    #[serde(default)]
    pub job: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Job {
    pub name: String,
    #[serde(default)]
    weapons: Vec<String>,
    #[serde(default)]
    elements: Vec<String>,
}

impl Job {
    fn hits(&self, w: &str) -> bool {
        self.weapons.iter().chain(&self.elements).any(|x| x == w)
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Boss {
    pub name: String,
    #[serde(default)]
    section: String,
    #[serde(default)]
    shield: Option<i64>,
    #[serde(default)]
    weak: Vec<String>,
}

/// 收集清單上的一樣東西
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Item {
    pub name: String,
    #[serde(default)]
    kind: String,
    #[serde(default, rename = "where")]
    place: String,
    #[serde(default)]
    section: String,
    #[serde(default)]
    cond: String,
}

impl Item {
    /// 名字後面那一串：種類 · 在哪 · 哪一段 · 條件
    pub fn info(&self) -> String {
        [&self.kind, &self.place, &self.section, &self.cond]
            .into_iter()
            .filter(|s| !s.is_empty())
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

/// 隊伍裡的一個人：主職業、副職業（可以沒有）
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct Member {
    #[serde(default)]
    pub who: String,
    #[serde(default)]
    pub job: String,
    #[serde(default)]
    pub sub: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Progress {
    #[serde(default)]
    pub party: Vec<Member>,
    #[serde(default)]
    pub collected: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct GameData {
    #[serde(default)]
    pub chars: Vec<Char>,
    #[serde(default)]
    pub jobs: Vec<Job>,
    #[serde(default)]
    bosses: Vec<Boss>,
    #[serde(default)]
    pub items: Vec<Item>,
    #[serde(default)]
    pub progress: Progress,
    /// 下一堂那一節的節名與章名（頭目表、收集清單的「哪一段」對到哪一個都算）
    #[serde(default)]
    here: Vec<String>,
    /// 表還沒整理好時：遊戲學院編纂停著的那一句
    #[serde(default)]
    wait: Option<String>,
}

/// 下一隻頭目對這支隊伍：標題一句、每個弱點打不打得到、打不到的換誰
pub struct BossView {
    pub head: String,
    pub weak: Vec<(String, bool)>,
    pub fix: Vec<String>,
}

/// 畫面上四列（沒選的是空字串）→ 要存的隊伍：有人、有主職業的才算
pub fn party(rows: &[Member]) -> Vec<Member> {
    rows.iter()
        .filter(|m| !m.who.is_empty() && !m.job.is_empty())
        .cloned()
        .collect()
}

impl GameData {
    /// 隊伍面板要的角色表、職業表都有了
    pub fn ready(&self) -> bool {
        !self.chars.is_empty() && !self.jobs.is_empty()
    }

    /// 表還沒整理好那一句
    pub fn not_ready_text(&self) -> String {
        let who = "遊戲學院編纂";
        let w = self.wait.as_deref().map_or(
            format!("{who}整理完「歧路旅人2」的攻略就會有。"),
            |w| format!("{}。", stopped_words(who, w)),
        );
        format!("隊伍面板要用的角色表、職業表還沒整理出來：{w}你不用做什麼。")
    }

    /// 畫面上四列，從存的隊伍帶起
    pub fn rows(&self) -> Vec<Member> {
        let mut r = self.progress.party.clone();
        r.resize(PARTY, Member::default());
        r.truncate(PARTY);
        r
    }

    /// 第 i 列可以選的人：別列已經選的不列
    pub fn who_options(&self, rows: &[Member], i: usize) -> Vec<String> {
        let taken = |n: &str| rows.iter().enumerate().any(|(k, m)| k != i && m.who == n);
        (self.chars.iter())
            .filter(|c| !taken(&c.name))
            .map(|c| c.name.clone())
            .collect()
    }

    pub fn job_names(&self) -> Vec<String> {
        self.jobs.iter().map(|j| j.name.clone()).collect()
    }

    /// 換了人：還沒選主職業就先帶他的起始職業
    pub fn set_who(&self, m: &mut Member, who: String) {
        if m.job.is_empty() {
            if let Some(c) = self.chars.iter().find(|c| c.name == who) {
                m.job = c.job.clone();
            }
        }
        m.who = who;
    }

    /// 下一隻頭目：頭目表「哪一段」對到下一堂的節名或章名的第一隻；沒有 → 那一句
    pub fn boss(&self, party: &[Member]) -> std::result::Result<BossView, &'static str> {
        let Some(b) =
            (self.bosses.iter()).find(|b| !b.section.is_empty() && self.here.contains(&b.section))
        else {
            return Err("下一段沒有記在頭目表上的頭目（或課綱還沒排到）。");
        };
        let mine: Vec<&Job> = party
            .iter()
            .flat_map(|m| [Some(&m.job), m.sub.as_ref()])
            .flatten()
            .filter_map(|n| self.jobs.iter().find(|j| &j.name == n))
            .collect();
        let weak: Vec<_> = (b.weak.iter())
            .map(|w| (w.clone(), mine.iter().any(|j| j.hits(w))))
            .collect();
        let fix = if party.is_empty() {
            vec!["先選隊伍，這裡才算得出來。".to_owned()]
        } else {
            (weak.iter().filter(|(_, hit)| !hit))
                .map(|(w, _)| {
                    let jobs: Vec<_> = (self.jobs.iter().filter(|j| j.hits(w)))
                        .map(|j| j.name.as_str())
                        .collect();
                    if jobs.is_empty() {
                        format!("{w}：職業表裡沒有打得到它的職業，看老師的頭目那一格怎麼打")
                    } else {
                        format!(
                            "{w}：讓一個人換成{}（主職業或副職業都可以）",
                            jobs.join("、")
                        )
                    }
                })
                .collect()
        };
        let shield = b.shield.map_or(String::new(), |s| format!("（盾 {s}）"));
        Ok(BossView {
            head: format!("下一隻頭目：{}{shield}", b.name),
            weak,
            fix,
        })
    }

    /// 一開始要不要只看這附近：知道下一段在哪才有「這附近」
    pub fn near_default(&self) -> bool {
        !self.here.is_empty()
    }

    /// 收集清單要列的：只看這附近＝下一堂那一段可以拿的
    pub fn shown_items(&self, near: bool) -> Vec<&Item> {
        (self.items.iter())
            .filter(|i| !near || self.here.contains(&i.section))
            .collect()
    }

    pub fn collect_head(&self) -> String {
        format!(
            "收集 {}／{}",
            self.progress.collected.len(),
            self.items.len()
        )
    }

    pub fn empty_items_text(near: bool) -> &'static str {
        if near {
            "這一段沒有記在收集清單上的東西。"
        } else {
            "收集清單是空的。"
        }
    }

    pub fn has(&self, name: &str) -> bool {
        self.progress.collected.iter().any(|c| c == name)
    }

    /// 勾或取消一樣東西之後要存的整份
    pub fn toggled(&self, name: &str) -> Vec<String> {
        let mut c = self.progress.collected.clone();
        match c.iter().position(|x| x == name) {
            Some(i) => {
                c.remove(i);
            }
            None => c.push(name.to_owned()),
        }
        c
    }
}

impl Client {
    /// 這款遊戲的表＋他存的進度＋下一段是哪一節
    pub fn tutor_game(&self, game: &str) -> Result<GameData> {
        self.get_json(
            &format!("/knowledge/agents/tutor/game/{}", url_seg(game)),
            &[],
        )
    }

    /// 存隊伍或收集（給了哪個存哪個）；回存好的樣子
    pub fn save_game(
        &self,
        game: &str,
        party: Option<&[Member]>,
        collected: Option<&[String]>,
    ) -> Result<Progress> {
        let mut body = serde_json::Map::new();
        if let Some(p) = party {
            body.insert("party".into(), serde_json::json!(p));
        }
        if let Some(c) = collected {
            body.insert("collected".into(), serde_json::json!(c));
        }
        let path = format!("/knowledge/agents/tutor/game/{}/progress", url_seg(game));
        let mut r = self.put(&path, &body).and_then(check_detail)?;
        Ok(r.body_mut().read_json()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> GameData {
        serde_json::from_value(serde_json::json!({
            "game": "ot2", "folder": "歧路旅人2",
            "chars": [{"name": "歐休特", "en": "Osvald", "job": "學者"}, {"name": "卡斯提", "en": "Castti", "job": "藥師"},
                      {"name": "希卡莉", "en": "Hikari", "job": "劍士"}],
            "jobs": [{"name": "學者", "en": "", "weapons": ["杖"], "elements": ["火", "冰", "雷"]},
                     {"name": "藥師", "en": "", "weapons": ["斧"], "elements": ["冰"]},
                     {"name": "劍士", "en": "", "weapons": ["劍"], "elements": []},
                     {"name": "神官", "en": "", "weapons": ["杖"], "elements": ["光"]}],
            "bosses": [{"name": "白狼", "en": "", "section": "第一章 雪原", "shield": 18, "weak": ["劍", "火", "光"]}],
            "items": [{"name": "火焰石", "kind": "素材", "where": "洞窟", "section": "第一章 雪原", "cond": ""},
                      {"name": "銀劍", "kind": "武器", "where": "城鎮", "section": "第二章", "cond": "夜晚"}],
            "progress": {"party": [{"who": "歐休特", "job": "學者", "sub": null}], "collected": ["銀劍"]},
            "here": ["白狼", "第一章 雪原"], "wait": null}))
        .unwrap()
    }

    #[test]
    fn 遊戲_隊伍打得到哪些弱點_收集() {
        let d = data();
        assert!(d.ready());
        let mut rows = d.rows();
        assert_eq!(rows.len(), PARTY);
        assert_eq!(party(&rows).len(), 1, "空的那幾列不算");
        // 別列選過的人不列；換人先帶起始職業
        assert_eq!(d.who_options(&rows, 1), ["卡斯提", "希卡莉"]);
        d.set_who(&mut rows[1], "卡斯提".into());
        assert_eq!(rows[1].job, "藥師");

        let b = d.boss(&party(&rows)).unwrap();
        assert_eq!(b.head, "下一隻頭目：白狼（盾 18）");
        assert_eq!(
            b.weak,
            [
                ("劍".into(), false),
                ("火".into(), true),
                ("光".into(), false)
            ]
        );
        assert_eq!(
            b.fix,
            [
                "劍：讓一個人換成劍士（主職業或副職業都可以）",
                "光：讓一個人換成神官（主職業或副職業都可以）"
            ]
        );
        // 副職業也算
        rows[1].sub = Some("神官".into());
        assert_eq!(d.boss(&party(&rows)).unwrap().fix.len(), 1);
        assert_eq!(d.boss(&[]).unwrap().fix, ["先選隊伍，這裡才算得出來。"]);
        // 頭目沒寫在哪一節（空字串）不算「下一隻」，就算這附近也有空的節名（審查 74ee91a）
        let mut odd = d.clone();
        odd.here.push(String::new());
        (odd.bosses).insert(
            0,
            Boss {
                name: "沒標節".into(),
                ..Boss::default()
            },
        );
        assert_eq!(odd.boss(&[]).unwrap().head, "下一隻頭目：白狼（盾 18）");

        assert_eq!(d.collect_head(), "收集 1／2");
        assert!(d.near_default());
        assert_eq!(d.shown_items(true).len(), 1);
        assert_eq!(d.shown_items(true)[0].info(), "素材 · 洞窟 · 第一章 雪原");
        assert_eq!(d.toggled("火焰石"), ["銀劍", "火焰石"]);
        assert!(d.toggled("銀劍").is_empty());

        let empty = GameData {
            wait: Some("暫停中 · 額度用完".into()),
            ..GameData::default()
        };
        assert!(!empty.ready());
        assert_eq!(
            empty.not_ready_text(),
            "隊伍面板要用的角色表、職業表還沒整理出來：遊戲學院編纂暫停中（額度用完）。你不用做什麼。"
        );
        assert!(empty.boss(&[]).is_err());
        // 存的時候 sub 是 null 也照送
        assert_eq!(
            serde_json::to_value(&rows[0]).unwrap(),
            serde_json::json!({"who": "歐休特", "job": "學者", "sub": null})
        );
    }
}
