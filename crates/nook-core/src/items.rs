//! 角色格存的紀錄（#585 第二批，`GET /knowledge/items`）：學習需求、討論結論（Natasha）、選集推薦（選集員）。桌面和 Android 共用。
//! 後端只回本人的，草稿也已經濾掉；校對結果、校對紀錄、問答選錄是內部維護用的，這裡不收。

use serde::Deserialize;

use crate::api::{lenient, lenient_vec, Client, Result};

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Item<T> {
    pub id: i64,
    #[serde(default)]
    pub status: Option<String>,
    pub data: T,
    /// 站長原話（只有學習需求有）
    #[serde(default)]
    pub quote: Option<String>,
    #[serde(default)]
    check: Option<String>,
    #[serde(default)]
    verified_by: Option<String>,
}

impl<T> Item<T> {
    pub fn checked(&self) -> Option<String> {
        checked(self.check.as_deref()?, self.verified_by.as_deref())
    }

    pub fn status(&self) -> &str {
        self.status.as_deref().unwrap_or_default()
    }
}

/// 角色在畫面上的名字，後面直接接中文（英文的帶一個空格）
pub fn role_name(id: &str) -> String {
    match id.split('-').next().unwrap_or(id) {
        "natasha" => "Natasha ".into(),
        "fact" => "查核員".into(),
        "teacher" => "老師".into(),
        "curator" => "選集員".into(),
        "librarian" => "圖書館員".into(),
        "editor" => "編纂".into(),
        _ => format!("{id} "),
    }
}

/// 誰核對過（`check`、`verified_by`，跟 Wiki 頁 frontmatter 同一套）。
/// 角色名是它自己報的，程式擋不住換名字核自己的，所以寫「（自報）」；顯示前照一般文字處理
pub(crate) fn checked(check: &str, by: Option<&str>) -> Option<String> {
    match (check.trim(), by.unwrap_or_default().trim()) {
        ("role", who) if !who.is_empty() => Some(format!("{}核過（自報）", role_name(who))),
        ("tool", _) => Some("程式檢查過".into()),
        _ => None,
    }
}

/// 做好的東西在哪
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Link {
    pub kind: String,
    #[serde(rename = "ref")]
    pub at: String,
}

impl Link {
    /// 鈕上的字；App 裡開不了的（書、問答）是 None。`course` 的 ref 是老師 id，畫面換成那一科的名字
    pub fn label(&self) -> Option<String> {
        match self.kind.as_str() {
            _ if self.at.is_empty() => None,
            "wiki" => self.at.rsplit('/').next().map(str::to_owned),
            "video" => Some("影片".into()),
            "course" => Some(self.at.clone()),
            _ => None,
        }
    }
}

/// 學習需求：站長說過想學的
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Need {
    pub topic: String,
    #[serde(default)]
    pub purpose: String,
    #[serde(default, deserialize_with = "lenient")]
    pub links: Vec<Link>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Dissent {
    pub role: String,
    pub view: String,
}

/// 討論結論
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Talk {
    pub topic: String,
    pub conclusion: String,
    #[serde(default, deserialize_with = "lenient")]
    pub dissent: Vec<Dissent>,
    /// 還沒有答案的
    #[serde(default, deserialize_with = "lenient")]
    pub open: Vec<String>,
    #[serde(default)]
    pub date: String,
}

/// 選集推薦
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Pick {
    #[serde(default)]
    pub video_id: String,
    #[serde(default)]
    pub reason: String,
    /// 整理成的 wiki 頁
    #[serde(default)]
    pub page: String,
}

/// 還沒完成的在前；各自照後端的順序（新的在前）
fn by_done(mut l: Vec<Item<Need>>) -> Vec<Item<Need>> {
    l.sort_by_key(|n| n.status() == "完成");
    l
}

/// 「今天沒有」那筆、被編纂退回的不放
fn usable(mut l: Vec<Item<Pick>>) -> Vec<Item<Pick>> {
    l.retain(|p| !p.data.video_id.is_empty() && p.status() != "退回");
    l
}

impl Client {
    // shortcut: 只拿最新的 100 筆，不翻頁；畫面要能往回看更舊的時再接 next
    fn items<T: serde::de::DeserializeOwned>(&self, kind: &str) -> Result<Vec<Item<T>>> {
        let mut v: serde_json::Value =
            self.get_json("/knowledge/items", &[("kind", kind.into())])?;
        // 不用 v["items"]：回來的不是物件時 IndexMut 會 panic
        Ok(lenient_vec(
            v.get_mut("items").map(|i| i.take()).unwrap_or_default(),
        ))
    }

    pub fn needs(&self) -> Result<Vec<Item<Need>>> {
        Ok(by_done(self.items("need")?))
    }

    pub fn talks(&self) -> Result<Vec<Item<Talk>>> {
        self.items("discussion")
    }

    pub fn picks(&self) -> Result<Vec<Item<Pick>>> {
        Ok(usable(self.items("pick")?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read<T: serde::de::DeserializeOwned>(s: &str) -> Vec<Item<T>> {
        lenient_vec(serde_json::from_str(s).unwrap())
    }

    #[test]
    fn 學習需求_沒完成的在前_壞的那筆跳過() {
        let l = by_done(read(
            r#"[{"id":3,"status":"完成","data":{"topic":"毛利率","links":[{"kind":"wiki","ref":"財經/毛利率"},{"kind":"book","ref":"9"},{"kind":"course"}]},"check":"tool"},
                {"id":2,"status":"待接","data":{"topic":"韓文"},"quote":"我想學韓文"},
                {"id":1,"data":{}}]"#,
        ));
        assert_eq!(l.iter().map(|n| n.id).collect::<Vec<_>>(), [2, 3]);
        assert_eq!(l[0].quote.as_deref(), Some("我想學韓文"));
        let links: Vec<_> = l[1].data.links.iter().map(Link::label).collect();
        assert_eq!(links, [Some("毛利率".to_owned()), None]); // 書在這裡開不了；缺 ref 的丟掉
        assert_eq!(l[1].checked().as_deref(), Some("程式檢查過"));
    }

    #[test]
    fn 選集_今天沒有和退回的不放() {
        let l = usable(read(
            r#"[{"id":4,"status":"待整理","data":{"video_id":"","none_reason":"沒有新的"}},
                {"id":3,"status":"退回","data":{"video_id":"a"}},
                {"id":2,"status":"已成頁","data":{"video_id":"b","reason":"講得清楚","page":"影音/b"}}]"#,
        ));
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].data.page, "影音/b");
    }

    #[test]
    fn 誰核過_自己送的值不標() {
        assert_eq!(checked("self", Some("librarian")), None);
        assert_eq!(checked("none", None), None);
        assert_eq!(checked("role", None), None);
        assert_eq!(
            checked("role", Some("teacher-ko")).as_deref(),
            Some("老師核過（自報）")
        );
    }
}
