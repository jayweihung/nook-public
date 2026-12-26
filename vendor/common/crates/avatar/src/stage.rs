//! 一條執行緒擁有人物和離屏 GPU，照 App 給的臉一直畫（從 Nook 桌面版的 stage.rs 來）。講話的時候 30fps，其他 15fps；
//! 畫好的那幀沒人拿就不畫下一幀：面板收起、視窗被蓋住、App 在背景自己停。放掉 [`Stage`] 就停下、放掉模型。
//! 不出聲的 App 用的：嘴照正在寫的那句動（[`silent_level`]）。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use common_chat::Face;

use crate::file::{self, Fetch, No};
use crate::render::Offscreen;
use crate::{motion::silent_level, Avatar, AvatarInput, AvatarState, Mood};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Loading,
    Ready,
    /// 這把金鑰不能看她：畫面改用退路，不再試
    Refused,
    /// 下載不到、模型壞了、GPU 起不來：畫面改用退路，之後可以再試
    Failed(String),
}

/// 畫好的一幀：預乘 alpha 的 RGBA，`bgra` 開的是 BGRA
pub struct Shot {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

pub struct Stage {
    face: Arc<Mutex<Face>>,
    shot: Arc<Mutex<Option<Shot>>>,
    status: Arc<Mutex<Status>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Stage {
    /// 放掉之後模型檔不會再寫回來，可以接著 [`file::forget`]
    fn drop(&mut self) {
        file::halt(&self.stop);
    }
}

/// 一秒畫幾幀
fn fps(s: AvatarState) -> f64 {
    match s {
        AvatarState::Speaking => 30.0,
        _ => 15.0,
    }
}

fn input(face: Face) -> AvatarInput {
    let (state, words, mood) = match face {
        Face::Idle => (AvatarState::Idle, String::new(), None),
        Face::Listening => (AvatarState::Listening, String::new(), None),
        Face::Thinking => (AvatarState::Thinking, String::new(), None),
        Face::Speaking(w, m) => (AvatarState::Speaking, w, m),
    };
    AvatarInput {
        state,
        mood: mood.as_deref().and_then(Mood::parse),
        level: 0.0,
        words,
        look_at: None,
        pointing: false,
    }
}

impl Stage {
    /// 模型存在 `dir` 的 `name`，沒有才用 `fetch` 下載。畫布高 `h`（像素，寬是 2/3）
    pub fn start(fetch: Fetch, dir: PathBuf, name: &str, h: u32, bgra: bool) -> Stage {
        let s = Stage {
            face: Arc::default(),
            shot: Arc::default(),
            status: Arc::new(Mutex::new(Status::Loading)),
            stop: Arc::default(),
        };
        let (face, shot, status) = (s.face.clone(), s.shot.clone(), s.status.clone());
        let (stop, name) = (s.stop.clone(), name.to_owned());
        std::thread::spawn(move || {
            let ready = (|| {
                let bytes = file::load(&fetch, &dir, &name, &stop)?;
                let avatar =
                    Avatar::load(&bytes).map_err(|e| No::Lost(format!("模型讀不了：{e}")))?;
                let gpu = Offscreen::new(&avatar.model, h * 2 / 3, h)
                    .map_err(|e| No::Lost(format!("GPU 起不來：{e}")))?;
                Ok::<_, No>((avatar, gpu))
            })();
            let (mut avatar, mut gpu) = match ready {
                Ok(v) => v,
                Err(e) => {
                    *lock(&status) = match e {
                        No::Refused => Status::Refused,
                        No::Lost(e) => Status::Failed(e),
                    };
                    return;
                }
            };
            *lock(&status) = Status::Ready;
            let mut last = Instant::now();
            let mut words = (String::new(), last);
            while !stop.load(Ordering::SeqCst) {
                if lock(&shot).is_some() {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                let mut inp = input(lock(&face).clone());
                // 同一句一直長：嘴接著動，不從頭來
                if words.0.is_empty() || !inp.words.starts_with(&words.0) {
                    words.1 = Instant::now();
                }
                words.0.clone_from(&inp.words);
                inp.level = silent_level(&inp.words, words.1.elapsed().as_secs_f64());
                let dt = last.elapsed().as_secs_f64();
                last = Instant::now();
                let f = avatar.update(&inp, dt);
                let (mut px, _) = gpu.draw(&avatar.model, &f);
                let (w, h) = gpu.size();
                if bgra {
                    for p in px.as_chunks_mut::<4>().0 {
                        p.swap(0, 2);
                    }
                }
                *lock(&shot) = Some(Shot { w, h, px });
                let wait = Duration::from_secs_f64(1.0 / fps(inp.state));
                std::thread::sleep(wait.saturating_sub(last.elapsed()));
            }
            // 放掉了，或背景問到這把金鑰不能看了
            *lock(&status) = Status::Refused;
            *lock(&shot) = None;
        });
        s
    }

    pub fn set(&self, face: Face) {
        *lock(&self.face) = face;
    }

    pub fn status(&self) -> Status {
        lock(&self.status).clone()
    }

    /// 有還沒拿的一幀
    pub fn fresh(&self) -> bool {
        lock(&self.shot).is_some()
    }

    /// 拿走新的一幀（沒有新的是 None），拿了才畫下一幀
    pub fn take(&self) -> Option<Shot> {
        lock(&self.shot).take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("common-stage-{name}-{}", std::process::id()))
    }

    #[test]
    fn a_bad_model_says_so() {
        let d = dir("bad");
        let s = Stage::start(
            Arc::new(|_| Ok(Some((vec![1], None)))),
            d.clone(),
            "a",
            30,
            false,
        );
        let t = Instant::now();
        while s.status() == Status::Loading && t.elapsed().as_secs() < 5 {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(matches!(s.status(), Status::Failed(e) if e.starts_with("模型讀不了")));
        assert!(!s.fresh() && s.take().is_none());
        file::forget(&d);
    }

    /// 下載到一半登出：放掉再刪，下載回來也不會把模型寫回去
    #[test]
    fn nothing_is_left_when_dropped_during_the_download() {
        let d = dir("drop");
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let (done, seen) = std::sync::mpsc::channel::<()>();
        let wait = Mutex::new(wait);
        let fetch: Fetch = Arc::new(move |_| {
            done.send(()).unwrap();
            wait.lock().unwrap().recv().unwrap();
            Ok(Some((vec![1], Some("x".into()))))
        });
        let s = Stage::start(fetch, d.clone(), "a", 30, false);
        let status = s.status.clone();
        seen.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(s);
        file::forget(&d);
        go.send(()).unwrap();
        let t = Instant::now();
        while *lock(&status) == Status::Loading && t.elapsed().as_secs() < 5 {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(*lock(&status), Status::Failed("已停下".into()));
        assert!(!d.exists());
    }
}
