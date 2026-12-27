//! 一直聊要不要自己開始（#1260）。預設就聊，不用先按那顆；會開麥克風的都是他自己做的那一下。
//! QuarkTech 和 Nook、電腦和手機都問 [`start`]，自己不另外判斷。

/// 他做了什麼
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    /// 按開始聊的那顆（麥克風、一直聊）
    Talk,
    /// 按「講解這句」、建議的問題這類按鈕替他問的，或按著說話問的
    Button,
    /// 打字送出
    Type,
    /// 按開她那欄、那頁，走進教室，或點輸入框
    Open,
    /// 不是他按的：開 App 還原、換到下一節、通知、連結、自動播放
    Own,
}

/// 那一下的狀況
#[derive(Debug, Clone, Copy, Default)]
pub struct Now {
    /// 不能聊的地方：日報、開著自己電腦上的東西、沒登入、沒有權限
    pub never: bool,
    /// 這次開著 App 按過「結束」（Natasha 和老師同一個；登出、再按一直聊就清掉）
    pub ended: bool,
    /// 念稿開關開著
    pub voice: bool,
    /// 別的 App 正在用麥克風（開會、通話）
    pub busy: bool,
    /// 有聲音在播：影音、課，手機還有別的 App 的音樂
    pub playing: bool,
    /// 正在跟另一位聊
    pub other: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    Yes,
    No,
    /// 別的 App 在用麥克風：不開，要說一聲（[`BUSY`]）
    Busy,
}

pub const BUSY: &str = "別的 App 正在用麥克風，先不聽。要聊就自己按開";

/// 暫停中的聊天要接著聽時，別的 App 在用麥克風：整個結束
pub const BUSY_BACK: &str = "別的 App 正在用麥克風，先結束聊天了。要聊就自己按開";

pub fn start(by: By, now: Now) -> Start {
    let wants = match by {
        By::Own => false,
        By::Talk | By::Button => true,
        By::Type => !now.ended && now.voice,
        // 只是打開來看，不停影音、不停課、不換人
        By::Open => !now.ended && now.voice && !now.playing && !now.other,
    };
    match wants && !now.never {
        false => Start::No,
        true if now.busy && by != By::Talk => Start::Busy,
        true => Start::Yes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: Now = Now {
        never: false,
        ended: false,
        voice: true,
        busy: false,
        playing: false,
        other: false,
    };
    const HIS: [By; 4] = [By::Talk, By::Button, By::Type, By::Open];

    #[test]
    fn whatever_he_does_starts_it() {
        for by in HIS {
            assert_eq!(start(by, OK), Start::Yes, "{by:?}");
        }
        assert_eq!(start(By::Own, OK), Start::No);
    }

    #[test]
    fn never_there() {
        for by in HIS {
            let now = Now { never: true, ..OK };
            assert_eq!(start(by, now), Start::No, "{by:?}");
        }
    }

    /// 按過結束、念稿關著：只有他自己按了聊、按了講解才開
    #[test]
    fn ended_or_muted_waits_for_a_press() {
        for now in [Now { ended: true, ..OK }, Now { voice: false, ..OK }] {
            for by in [By::Talk, By::Button] {
                assert_eq!(start(by, now), Start::Yes, "{by:?}");
            }
            assert_eq!(start(By::Type, now), Start::No);
            assert_eq!(start(By::Open, now), Start::No);
        }
    }

    /// 開會時不會把會議錄進去：按著說話那句照送，但不留著聽；只有他自己按開始聊的那顆照開
    #[test]
    fn a_meeting_keeps_it_shut() {
        let now = Now { busy: true, ..OK };
        assert_eq!(start(By::Talk, now), Start::Yes);
        for by in [By::Button, By::Type, By::Open] {
            assert_eq!(start(by, now), Start::Busy, "{by:?}");
        }
        // 本來就不會開的不用說
        let ended = Now { ended: true, ..now };
        assert_eq!(start(By::Type, ended), Start::No);
    }

    /// 只是打開來看：影音、課照播，正在跟老師聊的不換人；問了一句才換
    #[test]
    fn opening_her_stops_nothing() {
        for now in [
            Now {
                playing: true,
                ..OK
            },
            Now { other: true, ..OK },
        ] {
            assert_eq!(start(By::Open, now), Start::No);
            assert_eq!(start(By::Type, now), Start::Yes);
        }
    }
}
