//! Natasha 和老師的人物（介面 §①）：一條執行緒擁有 nook-draw 的 Avatar 和離屏 GPU，照 App 給的 AvatarInput 一直畫，
//! 畫好的一幀換成 gpui 的 RenderImage。講話、聽的時候 30fps，其他 15fps，看不到就停。
//! 模型（VRM，授權不可再散佈）從後端下載，只存在 App 私人資料夾（快取資料夾旁的 natasha/），登出時刪掉。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui_kit::{rgb, Hsla, RenderImage};
use nook_core::api::Client;
use nook_core::avatar_file;
use nook_core::look::Figure;
use nook_core::natasha::avatar_key;
use nook_draw::avatar::file::{self as model_file, Fetch, No};
use nook_draw::avatar::render::{Offscreen, RenderError};
use nook_draw::avatar::{Avatar, AvatarInput, AvatarState, Mood};

use crate::theme::{self, Tokens};

/// 畫布高（像素，人的寬是 2/3）：角落最大 204 點高、只露頭和肩膀，2 倍像素剛好不用放大
const FINE: u32 = 940;
/// 設定「一般」：省電
const PLAIN: u32 = 520;

/// 照設定的細緻、一般要的畫布高
fn fine() -> u32 {
    match theme::look().figure {
        Figure::Fine => FINE,
        _ => PLAIN,
    }
}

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

/// 登出、金鑰失效：模型一起刪。先停掉人物再叫
pub fn forget_model() {
    if let Some(dir) = model_dir() {
        model_file::forget(&dir);
    }
}

fn canvas(avatar: &Avatar, h: u32) -> Result<Offscreen, RenderError> {
    Offscreen::new(&avatar.model, h * 2 / 3, h)
}

/// 輸入列旁邊留得下人物：文字這麼寬
pub const BESIDE_W: f32 = 700.;

/// 角落的人物多大（寬、高，點）：文字是主角，看得清楚臉就好（站長 #1050）。
/// Natasha 在右欄、整頁，老師在上課，都一樣大（站長 #1251）
const CORNER: (f32, f32) = (120., 136.);
/// 指的時候往左多露框寬的幾分之幾；放下手的這段時間繼續露著
const REACH: f32 = 0.25;
const LOWER: Duration = Duration::from_millis(700);

/// 右下角的人物，Natasha 和老師同一塊：像直播主，去背的上半身站在下面那列後面，沒有框（畫法在 common-avatar-gpui，跟 qt-app 同一份）。
/// 背後一圈主色的光淡到邊緣就沒了，`loud`（0..1）越大越亮。還沒畫好是圓裡一個字
pub fn corner(
    frame: Option<Arc<RenderImage>>,
    name: &'static str,
    loud: f32,
    reach: bool,
    t: &Tokens,
) -> gpui_kit::Div {
    // 畫面縮放照乘（common 那份不知道 Nook 的縮放）；還沒畫好那個字不跟著字大小設定
    let (w, h) = CORNER;
    let z = theme::zoom();
    // 指左邊的內容時手伸出框外
    let out = if reach { w * REACH * z } else { 0. };
    common_avatar_gpui::corner_reach(
        frame,
        name,
        loud,
        (w * z, h * z),
        out,
        Hsla::from(rgb(t.accent)),
    )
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
    stop: Arc<AtomicBool>,
    /// 上次指著是什麼時候
    pointed: Mutex<Option<Instant>>,
    /// 下一幀要演的反應
    react: Arc<Mutex<Option<Mood>>>,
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
            stop: Arc::default(),
            react: Arc::default(),
            pointed: Mutex::default(),
        };
        let react = s.react.clone();
        let (input, frame, count, status, visible, stop) = (
            s.input.clone(),
            s.frame.clone(),
            s.count.clone(),
            s.status.clone(),
            s.visible.clone(),
            s.stop.clone(),
        );
        std::thread::spawn(move || {
            let ready = (|| {
                let dir = model_dir().ok_or("沒有放模型的資料夾")?;
                let name = avatar_file::file_name(tutor.as_deref());
                let who = avatar_key(tutor.as_deref());
                let fetch: Fetch = Arc::new(move |have| {
                    avatar_file::fetch(&api, tutor.as_deref(), have)
                        .map_err(|e| e.map_or(No::Refused, No::Lost))
                });
                let bytes = model_file::load(&fetch, &dir, &name, &stop).map_err(|e| match e {
                    No::Refused => avatar_file::REFUSED.to_string(),
                    No::Lost(e) => e,
                })?;
                let mut avatar = Avatar::load(&bytes).map_err(|e| format!("模型讀不了：{e}"))?;
                avatar.set_persona(&who);
                avatar.high_point = true;
                let h = fine();
                let gpu = canvas(&avatar, h).map_err(|e| format!("GPU 起不來：{e}"))?;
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
                let want = fine();
                if want != h {
                    // 換不成就照舊的大小畫，不再試
                    h = want;
                    if let Ok(g) = canvas(&avatar, h) {
                        gpu = g;
                    }
                }
                if let Some(mood) = lock(&react).take() {
                    avatar.react(mood);
                }
                let inp = lock(&input).clone();
                let fps = match inp.state {
                    AvatarState::Listening | AvatarState::Speaking | AvatarState::Interrupted => {
                        30.0
                    }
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
        let mut input = lock(&self.input);
        let before = input.pointing;
        f(&mut input);
        if before || input.pointing {
            *lock(&self.pointed) = Some(Instant::now());
        }
    }

    /// 手還舉著（或正在放下）：角落要往左多露一段
    pub fn reaching(&self) -> bool {
        lock(&self.input).pointing || lock(&self.pointed).is_some_and(|t| t.elapsed() < LOWER)
    }

    /// 他答了題：馬上演一下，不用在講話
    pub fn answered(&self, ok: bool) {
        *lock(&self.react) = Some(if ok { Mood::Praise } else { Mood::Regret });
    }

    pub fn visible(&self, v: bool) {
        self.visible.store(v, Ordering::Relaxed);
    }

    pub fn status(&self) -> Status {
        lock(&self.status).clone()
    }

    pub fn frame(&self) -> Option<Arc<RenderImage>> {
        lock(&self.frame).clone()
    }
}
