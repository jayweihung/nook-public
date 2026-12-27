//! 一直聊：切句、等他講完、插話、安靜多久結束都在 common-voice（電腦、手機、QuarkTech 同一份），
//! 這裡只把聽寫的錯誤換成它認得的。

pub use common_chat::{go_on_only, hold_only};
pub use common_voice::live::*;
pub use common_voice::stay;
pub use common_voice::turns;
use common_voice::Fail;

use crate::api::ApiError;

impl From<ApiError> for Fail {
    fn from(e: ApiError) -> Fail {
        match e {
            ApiError::Http(429) => Fail::Busy,
            // 後端換版、聽寫的那台沒接上：common 會拿同一句再試，不行才跟他說
            ApiError::Http(500..=599) | ApiError::Refused(500..=599, _) | ApiError::Network(_) => {
                Fail::Lost
            }
            ApiError::Unauthorized => Fail::Login(e.to_string()),
            e => Fail::Other(e.to_string()),
        }
    }
}
