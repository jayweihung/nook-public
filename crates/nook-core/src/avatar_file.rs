//! 人物模型檔（VRM，授權不可再散佈）：存、刪、ETag 在 `common_avatar::file`（跟 qt-app 同一份）。
//! 這裡只有 Nook 這邊的兩樣：存檔名，和把後端接成它要的下載（電腦版、手機版各包成 `Fetch`）。

use crate::api::{ApiError, Client};
use crate::natasha::avatar_key;

/// 存檔名：Natasha 是 None，老師給 id
pub fn file_name(tutor: Option<&str>) -> String {
    format!("{}.vrm", avatar_key(tutor))
}

/// 這把金鑰不能拿模型時給畫面的話
pub const REFUSED: &str = "這個帳號不能拿人物的模型";

/// 下載模型（`common_avatar::file::Fetch` 那一格）：`have` 是手上那份的 ETag，空的就整個下載；沒換過回 None。
/// 錯誤是 None：這把金鑰不能拿（401、403），手上那份也要刪；Some 是連不上、壞了
#[allow(clippy::type_complexity)]
pub fn fetch(
    api: &Client,
    tutor: Option<&str>,
    have: &str,
) -> Result<Option<(Vec<u8>, Option<String>)>, Option<String>> {
    let got = if have.is_empty() {
        api.avatar(tutor).map(Some)
    } else {
        (api.avatar_newer(tutor, have)).map(|n| n.map(|(b, t)| (b, Some(t))))
    };
    got.map_err(|e| match e {
        ApiError::Unauthorized | ApiError::Http(403) => None,
        e => Some(format!("模型下載不到：{e}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 存檔名() {
        assert_eq!(file_name(None), "manager.chief.vrm");
    }
}
