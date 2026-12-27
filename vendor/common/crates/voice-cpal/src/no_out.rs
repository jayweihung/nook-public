//! Linux：沒有喇叭（見 lib.rs）

use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex};

use crate::Play;

pub struct Stream;
/// 名字只有測試在用：換了裝置的那幾題，Linux 也跑
#[derive(Clone, PartialEq, Debug)]
pub struct DeviceId(pub String);

pub fn now() -> Option<DeviceId> {
    None
}

pub fn open(_: Arc<Mutex<Play>>, _: Arc<AtomicU32>) -> Result<(Stream, u32), String> {
    Err("找不到喇叭".into())
}
