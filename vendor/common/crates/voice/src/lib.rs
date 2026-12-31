//! 跟 Natasha（和老師）用聲音聊：她邊寫邊切句拿去念、聽他講完了沒、她在念時開口就停。
//! 不連網、沒有金鑰、不寫檔、不寫 log；聲音只在記憶體。念稿、聽寫、播放、麥克風由 App 給。
//! 2026-12-26 從 nook `5efe775` 的 nook-core（natasha.rs、ear.rs、chat.rs）搬來，之前的歷史在 nook。

mod alike;
pub mod ear;
pub mod ended;
pub mod live;
pub mod open_mic;
pub mod silent;
pub mod slot;
pub mod speech;
pub mod stay;
pub mod turns;

/// 聽寫沒成；帶的字是給人看的原因
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fail {
    /// 429：一分鐘送太多句
    Busy,
    /// 503、連不上、逾時
    Lost,
    /// 401：要重新登入
    Login(String),
    Other(String),
}
