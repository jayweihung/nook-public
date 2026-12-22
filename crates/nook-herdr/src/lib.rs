//! 本機 Wiki 旁的 Natasha（#921）：問題交給同一台 Herdr 裡只讀的 Claude 格，回答從它的對話紀錄檔讀回來。
//! 家裡一筆都不連：這個 crate 沒有連網的套件，只跑 `hc` 的 ls、get、send、machine ls 四種。
//! 內容可能是公司的文件，錯誤訊息只給畫面看，不寫 log。

pub mod access;
pub mod ask;
pub mod cell;
pub mod hc;
pub mod said;

pub use ask::{Asked, Question};
pub use cell::{Cell, Role};
pub use hc::{Herdr, Stop};
pub use said::{Said, Watch};
