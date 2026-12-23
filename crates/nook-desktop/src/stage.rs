//! Natasha 和老師的人物（介面 §①）：一條執行緒擁有 nook-draw 的 Avatar 和離屏 GPU，照 App 給的 AvatarInput 一直畫，
//! 畫好的一幀換成 gpui 的 RenderImage。講話、聽的時候 30fps，其他 15fps，看不到就停。
//! 模型（VRM，授權不可再散佈）從後端下載，只存在 App 私人資料夾（快取資料夾旁的 natasha/），登出時刪掉。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui_kit::RenderImage;
use nook_core::api::Client;
use nook_draw::avatar::render::{Offscreen, RenderError};
use nook_draw::avatar::{Avatar, AvatarInput, AvatarState};

/// 畫的像素（介面建議桌面 320×480，乘 2 倍像素）
/// 畫布高（人的寬是 2/3）：右欄用小的，整頁放大看用大的才不糊
pub const SMALL: u32 = 960;
pub const LARGE: u32 = 1800;
/// 老師的圖左邊多留人寬的幾成：抬手指黑板才不會切到（16 位量過，最遠 0.38）
pub const HAND_ROOM: f32 = 0.4;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// 模型放哪：書的快取資料夾旁邊（Mac Library/Caches/Nook、Windows %LOCALAPPDATA%\Nook）
fn model_dir() -> Option<PathBuf> {
    Some(
        nook_core::cache::default_dir()
            .ok()?
            .parent()?
            .join("natasha"),
    )
}

/// 存模型、刪模型一次一個：登出先停再刪，存的人拿到鎖先看有沒有被停，刪完就不會又寫回來
static FILES: Mutex<()> = Mutex::new(());

/// 登出、金鑰失效：模型一起刪（授權只給登入的人看）。先停掉人物再叫
pub fn forget_model() {
    let _files = lock(&FILES);
    if let Some(dir) = model_dir() {
        if let Err(e) = std::fs::remove_dir_all(dir) {
            if e.kind() != std::io::ErrorKind::NotFound {
                eprintln!("nook: 刪不掉人物的模型：{e}");
            }
        }
    }
}

fn canvas(avatar: &Avatar, h: u32, teacher: bool) -> Result<Offscreen, RenderError> {
    let w = h * 2 / 3;
    let room = if teacher {
        (w as f32 * HAND_ROOM) as u32
    } else {
        0
    };
    let mut gpu = Offscreen::new(&avatar.model, w + room, h)?;
    gpu.hand_room = room;
    Ok(gpu)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Loading,
    Ready,
    /// 下載不到、模型壞了、GPU 起不來：畫面改用退路
    Failed(String),
}

pub struct Stage {
    input: Arc<Mutex<AvatarInput>>,
    frame: Arc<Mutex<Option<Arc<RenderImage>>>>,
    /// 每畫好一幀加一
    pub count: Arc<AtomicU64>,
    status: Arc<Mutex<Status>>,
    visible: Arc<AtomicBool>,
    /// 要的畫布高
    height: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
}

impl Drop for Stage {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Stage {
    /// tutor 給老師 id，None＝Natasha
    pub fn start(api: Arc<Client>, tutor: Option<&str>) -> Stage {
        let tutor = tutor.map(str::to_owned);
        let s = Stage {
            input: Arc::new(Mutex::new(AvatarInput {
                state: AvatarState::Idle,
                mood: None,
                level: 0.0,
                words: String::new(),
                look_at: None,
                pointing: false,
            })),
            frame: Arc::default(),
            count: Arc::default(),
            status: Arc::new(Mutex::new(Status::Loading)),
            visible: Arc::new(AtomicBool::new(true)),
            height: Arc::new(AtomicU32::new(SMALL)),
            stop: Arc::default(),
        };
        let (input, frame, count, status, visible, height, stop) = (
            s.input.clone(),
            s.frame.clone(),
            s.count.clone(),
            s.status.clone(),
            s.visible.clone(),
            s.height.clone(),
            s.stop.clone(),
        );
        std::thread::spawn(move || {
            let ready = (|| {
                let bytes = load(&api, tutor.as_deref(), &stop)?;
                let avatar = Avatar::load(&bytes).map_err(|e| format!("模型讀不了：{e}"))?;
                let h = height.load(Ordering::Relaxed);
                let gpu =
                    canvas(&avatar, h, tutor.is_some()).map_err(|e| format!("GPU 起不來：{e}"))?;
                Ok::<_, String>((avatar, gpu, h))
            })();
            let (mut avatar, mut gpu, mut h) = match ready {
                Ok(v) => v,
                Err(e) => {
                    *lock(&status) = Status::Failed(e);
                    return;
                }
            };
            *lock(&status) = Status::Ready;
            let mut last = Instant::now();
            while !stop.load(Ordering::SeqCst) {
                if !visible.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(100));
                    last = Instant::now();
                    continue;
                }
                let want = height.load(Ordering::Relaxed);
                if want != h {
                    // 換不成就照舊的大小畫，不再試
                    h = want;
                    if let Ok(g) = canvas(&avatar, h, tutor.is_some()) {
                        gpu = g;
                    }
                }
                let inp = lock(&input).clone();
                let fps = match inp.state {
                    AvatarState::Listening | AvatarState::Speaking => 30.0,
                    _ => 15.0,
                };
                let dt = last.elapsed().as_secs_f64();
                last = Instant::now();
                let f = avatar.update(&inp, dt);
                let (mut px, _) = gpu.draw(&avatar.model, &f);
                let (w, h) = gpu.size();
                // gpui 要 BGRA
                for p in px.as_chunks_mut::<4>().0 {
                    p.swap(0, 2);
                }
                if let Some(buf) = image::RgbaImage::from_raw(w, h, px) {
                    *lock(&frame) = Some(Arc::new(RenderImage::new([image::Frame::new(buf)])));
                    count.fetch_add(1, Ordering::SeqCst);
                }
                let wait = Duration::from_secs_f64(1.0 / fps).saturating_sub(last.elapsed());
                std::thread::sleep(wait);
            }
        });
        s
    }

    pub fn set(&self, f: impl FnOnce(&mut AvatarInput)) {
        f(&mut lock(&self.input));
    }

    pub fn visible(&self, v: bool) {
        self.visible.store(v, Ordering::Relaxed);
    }

    /// 畫布高：[`SMALL`] 或 [`LARGE`]
    pub fn height(&self, h: u32) {
        self.height.store(h, Ordering::Relaxed);
    }

    pub fn status(&self) -> Status {
        lock(&self.status).clone()
    }

    pub fn frame(&self) -> Option<Arc<RenderImage>> {
        lock(&self.frame).clone()
    }
}

/// 模型（授權不可散佈）的資料夾只給自己讀（資安審查 1d2dd8c）；Windows 的使用者資料夾本來就只有自己
fn private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let _ = dir;
    Ok(())
}

/// 本機有就用，沒有就下載存起來
fn load(api: &Arc<Client>, tutor: Option<&str>, stop: &Arc<AtomicBool>) -> Result<Vec<u8>, String> {
    let dir = model_dir().ok_or("沒有放模型的資料夾")?;
    let name = format!("{}.vrm", nook_core::natasha::avatar_key(tutor));
    if let Ok(b) = std::fs::read(dir.join(&name)) {
        // 舊版存的資料夾也改成只給自己（資安審查 bd78532）
        let _ = private_dir(&dir);
        // 外型換過就在背景抓新的，下次打開是新的；連不上照用本機的
        let (api, tutor, stop) = (api.clone(), tutor.map(str::to_owned), stop.clone());
        std::thread::spawn(move || {
            let have = std::fs::read_to_string(dir.join(format!("{name}.etag")));
            match api.avatar_newer(tutor.as_deref(), &have.unwrap_or_default()) {
                Ok(Some((new, tag))) => {
                    let _ = save(&dir, &name, &new, Some(&tag), &stop);
                }
                Ok(None) => {}
                Err(e) => eprintln!("nook: 問不到人物有沒有換：{e}"),
            }
        });
        return Ok(b);
    }
    let (bytes, tag) = (api.avatar(tutor)).map_err(|e| format!("模型下載不到：{e}"))?;
    save(&dir, &name, &bytes, tag.as_deref(), stop)?;
    Ok(bytes)
}

/// 存模型和它的 ETag（先寫暫存檔再改名，下到一半不會留壞檔）。存不了下次再下載，不算錯；被停了才是錯
fn save(
    dir: &std::path::Path,
    name: &str,
    bytes: &[u8],
    tag: Option<&str>,
    stop: &AtomicBool,
) -> Result<(), String> {
    let _files = lock(&FILES);
    // 下載途中登出、退下了：不留檔
    if stop.load(Ordering::SeqCst) {
        return Err("已停下".into());
    }
    let (tmp, etag) = (
        dir.join(format!("{name}.part")),
        dir.join(format!("{name}.etag")),
    );
    let saved = std::fs::create_dir_all(dir)
        .and_then(|()| private_dir(dir))
        .and_then(|()| std::fs::write(&tmp, bytes))
        // 先拿掉舊的 ETag：換到一半斷掉，下次會重抓，不會拿新標記配舊模型
        .and_then(|()| match std::fs::remove_file(&etag) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        })
        .and_then(|()| std::fs::rename(&tmp, dir.join(name)))
        .and_then(|()| tag.map_or(Ok(()), |t| std::fs::write(&etag, t)));
    if let Err(e) = saved {
        eprintln!("nook: 模型存不了：{e}");
    }
    Ok(())
}
