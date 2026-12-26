//! Linux：沒有麥克風（見 lib.rs）；測試用檔案當麥克風的照樣能跑

use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Mutex};

pub use crate::out::{DeviceId, Stream};

pub fn now() -> Option<DeviceId> {
    None
}

pub fn open(
    _: Arc<Mutex<Vec<f32>>>,
    _: Arc<AtomicUsize>,
    _: Arc<AtomicBool>,
) -> Result<(Stream, u32, usize, String), String> {
    Err("找不到麥克風".into())
}
