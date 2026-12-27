//! Linux：沒有麥克風（見 lib.rs）；測試用檔案當麥克風的照樣能跑

use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Mutex};

use crate::mic::Opened;
pub use crate::out::DeviceId;

pub fn now() -> Option<DeviceId> {
    None
}

pub fn muted() -> Option<bool> {
    None
}

pub fn open(
    _: Arc<Mutex<Vec<f32>>>,
    _: Arc<AtomicUsize>,
    _: Arc<AtomicBool>,
) -> Result<Opened, String> {
    Err("找不到麥克風".into())
}

pub fn call(
    _: Arc<Mutex<Vec<f32>>>,
    _: Arc<AtomicUsize>,
    _: Arc<AtomicBool>,
    _: Arc<AtomicBool>,
) -> Result<Opened, String> {
    Err("這個系統沒有回音消除".into())
}
