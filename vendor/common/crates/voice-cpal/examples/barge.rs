//! 真喇叭量「她在念時也聽」：先請人插話，數她停了幾次；再請人安靜，數她被自己的聲音打斷幾次、送出幾句。
//! 走的是 App 用的 [`Speaker`] 和 [`Talk::lasting`]（系統的回音消除）。聲音只在記憶體，只寫數字。
//! 開著的時候有一個「停止」的視窗，最久 [`LONGEST`] 自己停。
//!
//! macOS 要包成 .app 才開得了麥克風（`examples/barge.sh`）；按兩下就跑，結果在 `~/natasha-barge.txt`。
//! ```sh
//! barge [結果檔 [每種音量幾分鐘 [聲音.raw…]]]   # 24000 Hz 單聲道 s16le；沒給就用 .app 裡的
//!                                          # 最後兩個是「請你插話」「請你安靜」
//! ```

use std::collections::VecDeque;
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use common_voice::live::{Hers, Said, Slips};
use common_voice::turns::{Act, Turns};
use common_voice_cpal::mic::{fake_mic, Mic, Talk};
use common_voice_cpal::Speaker;

const RATE: u32 = 24_000;
/// 音量、她在念時麥克風至少要是安靜時的幾倍：收不到她的聲音，0 次不算數
const LOUD: [(&str, f32, f32); 3] = [("小聲", 0.12, 1.5), ("平常", 0.4, 3.0), ("大聲", 1.0, 3.0)];
/// 請人插話：念多久、幾次以上才算過
const HIM: (f32, u32) = (1.5, 5);
/// 整個程式最多開多久
const LONGEST: Duration = Duration::from_secs(30 * 60);

#[cfg_attr(target_os = "linux", allow(dead_code))]
const TITLE: &str = "正在量 Natasha 聽不聽得到你插話";
#[cfg_attr(target_os = "linux", allow(dead_code))]
const TEXT: &str = "麥克風開著，全部約 20 分鐘。照她講的做：\n先 1 分半，她在念的時候請你隨便講話，看她停不停。\n之後請你安靜，她會愈念愈大聲，看她會不會自己停下來。\n聲音不存檔、不送出去，只記次數、時間和大小。最久 30 分鐘自己停。";

static OUT: Mutex<Option<File>> = Mutex::new(None);

fn say(s: &str) {
    println!("{s}");
    if let Some(f) = OUT.lock().unwrap().as_mut() {
        let _ = writeln!(f, "{s}");
    }
}

/// 寫最後一行就結束：麥克風和喇叭跟著程式一起關，不用等哪條執行緒理它
fn end(s: &str) -> ! {
    // 收視窗時等它的那條也會醒來：只有先到的寫
    static ONCE: Mutex<()> = Mutex::new(());
    let _first = ONCE.lock();
    say(s);
    os::close();
    std::process::exit(0)
}

fn scaled(raw: &[u8], gain: f32) -> Vec<u8> {
    (raw.as_chunks::<2>().0.iter())
        .flat_map(|&b| ((i16::from_le_bytes(b) as f32 * gain) as i16).to_le_bytes())
        .collect()
}

/// 等到麥克風有聲音進來（第一次要他按「允許」），回它的名字；這時還沒放聲音
fn mic_name() -> Result<String, String> {
    let from = Instant::now();
    loop {
        let talk = Talk::lasting(None, &Slips::default());
        std::thread::sleep(Duration::from_secs(4));
        if let Some(Mic::Stopped(why)) = talk.next() {
            return Err(why);
        }
        if !talk.name().is_empty() && !talk.dead() {
            return Ok(talk.name().into());
        }
        if from.elapsed() > Duration::from_secs(120) {
            return Err(format!("「{}」沒有聲音進來", talk.name()));
        }
    }
}

/// 平均多大聲
#[derive(Default)]
struct Level(f32, u32);

impl Level {
    fn add(&mut self, v: f32) {
        *self = Level(self.0 + v * v, self.1 + 1);
    }

    fn get(&self) -> f32 {
        (self.0 / self.1.max(1) as f32).sqrt()
    }
}

/// 停下來那一次的數字，看得出是她自己的聲音還是旁邊有人：不記聲音和字
struct Cut {
    /// 這種音量她念到第幾秒
    at: f32,
    /// 最近 [`NEAR`] 次麥克風多大聲：減掉她的聲音之前、之後
    raw: f32,
    left: f32,
    /// 減剩的跟她念的忽大忽小像不像：1 一模一樣、0 沒關係。喇叭到麥克風的慢多少都試過，取最像的
    like: f32,
}

/// 看最近幾次（一次 0.04 秒，共 1.2 秒）、最多慢幾次
const NEAR: usize = 30;
const LATE: usize = 10;

/// 她念多大聲、減剩多大聲、減之前多大聲，新的在後面
type Trace = VecDeque<[f32; 3]>;

fn cut(at: Duration, t: &Trace) -> Cut {
    let col = |k: usize, late: usize| -> Vec<f32> {
        let end = t.len().saturating_sub(late);
        t.range(end.saturating_sub(NEAR)..end)
            .map(|v| v[k])
            .collect()
    };
    let top = |v: Vec<f32>| v.into_iter().fold(0.0, f32::max);
    let left = col(1, 0);
    let like = (0..=LATE).map(|late| like(&col(0, late), &left));
    Cut {
        at: at.as_secs_f32(),
        raw: top(col(2, 0)),
        like: like.fold(0.0, f32::max),
        left: top(left),
    }
}

/// 兩串數字的相關係數；不一樣長（剛開始念）、沒有起伏的算 0
fn like(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
    let (ma, mb) = (mean(a), mean(b));
    let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        let (x, y) = (x - ma, y - mb);
        (ab, aa, bb) = (ab + x * y, aa + x * x, bb + y * y);
    }
    if aa * bb > 0.0 {
        ab / (aa * bb).sqrt()
    } else {
        0.0
    }
}

#[derive(Default)]
struct Count {
    cuts: Vec<Cut>,
    /// 她在念時開口、送去聽寫的（講到一半又開口而作廢的不算）
    send: u32,
    /// 她在念、也聽得到插話的時間
    open: Duration,
    spoke: Duration,
    deaf: bool,
    /// 系統減完之後一直是 0：App 會寫成「沒有聲音進來」
    dead: bool,
    /// 開了多久麥克風才好
    late: Option<Duration>,
    /// 還沒減掉她的聲音時麥克風多大聲：她在念、停下來
    hers: Level,
    quiet: Level,
}

/// `him`：這段請人插話，停下來的都當成他講的
fn run(speaker: &Speaker, clips: &[Vec<u8>], long: Duration, him: bool) -> Result<Count, String> {
    let slips = Slips::default();
    let talk = Talk::lasting(Some(speaker), &slips);
    // 系統減的看不到減之前多大聲：另外開一支一般的麥克風看（餵檔試流程時只有一份檔，不開）
    let plain = fake_mic()
        .is_none()
        .then(|| Talk::lasting(None, &Slips::default()));
    let raw = || plain.as_ref().map_or_else(|| talk.raw(), Talk::level);
    let (mut c, mut next, mut last) = (Count::default(), 0, Instant::now());
    let mut rest = Instant::now();
    let mut trace = Trace::new();
    let (mut turns, mut over) = (Turns::default(), false);
    let born = Instant::now();
    while c.spoke < long && !c.deaf {
        std::thread::sleep(Duration::from_millis(40));
        let gone = std::mem::replace(&mut last, Instant::now()).elapsed();
        if let Some(why) = speaker.take_error() {
            return Err(why.unwrap_or_default());
        }
        trace.push_back([speaker.level(), talk.level(), raw()]);
        if trace.len() > NEAR + LATE {
            trace.pop_front();
        }
        if speaker.speaking() {
            rest = Instant::now();
            c.spoke += gone;
            c.open += if talk.barge() { gone } else { Duration::ZERO };
            c.hers.add(raw());
        } else if rest.elapsed() > Duration::from_secs(4) {
            // 每段中間停 4 秒：剛開始念的那幾秒也量得到好幾次
            speaker.play(RATE, clips[next % clips.len()].clone());
            next += 1;
        } else if rest.elapsed() > Duration::from_secs(1) {
            c.quiet.add(raw());
        }
        talk.hers(if speaker.speaking() && !speaker.paused() {
            Hers::Speaking
        } else {
            Hers::Quiet
        });
        // 停、接著念都照 App 用的 [`Turns`]
        let act = match talk.next() {
            Some(Mic::Stopped(why)) => return Err(why),
            Some(Mic::Event(e)) => Some(turns.on(e)),
            None => None,
        };
        match act {
            Some(Act::Cut) => {
                c.cuts.push(cut(c.spoke, &trace));
                over = true;
                speaker.pause(true);
            }
            Some(Act::Hold) => speaker.pause(true),
            Some(Act::Listen(n)) => {
                // 不連後端：當作沒聽出字，請人插話那段當作聽到了
                let word = if him { "那外資呢" } else { "" };
                let said = talk.live.say(n, "", |_| Ok(Some(word.into())));
                if said != Said::Drop {
                    c.send += u32::from(std::mem::take(&mut over));
                }
                for a in turns.heard(said, talk.talking(), true) {
                    if matches!(a, Act::GoOn | Act::Say(_)) {
                        speaker.pause(false);
                    }
                }
            }
            _ => {}
        }
        if !talk.why().is_empty() {
            return Err(talk.why().into());
        }
        c.deaf |= slips.deaf();
        c.dead |= talk.dead();
        if c.late.is_none() && !talk.name().is_empty() {
            c.late = Some(born.elapsed());
        }
    }
    speaker.stop();
    speaker.pause(false);
    Ok(c)
}

/// 告訴旁邊的人接下來要做什麼：這時麥克風是關的
fn speech(speaker: &Speaker, clip: &[u8]) -> Result<(), String> {
    speaker.play(RATE, clip.to_vec());
    while speaker.speaking() {
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_secs(1));
    speaker
        .take_error()
        .map_or(Ok(()), |why| Err(why.unwrap_or_default()))
}

/// 每次停的數字：看得出是她自己的聲音還是旁邊有人
fn each(c: &Count) {
    for v in &c.cuts {
        say(&format!(
            "  念到第 {:.0} 秒停：麥克風 {:.4}、減掉她的聲音後 {:.4}、跟她念的像 {:.2}",
            v.at, v.raw, v.left, v.like
        ));
    }
}

/// 回最後一行寫什麼
fn all(clips: &[Vec<u8>], long: Duration) -> Result<&'static str, String> {
    let mic = mic_name()?;
    let volume = os::volume().map_or("讀不到".into(), |v| format!("{:.0}%", v * 100.0));
    say(&format!("麥克風「{mic}」，系統音量 {volume}"));
    // 假麥克風（`VOICE_MIC`＋`VOICE_ROOM`）試流程時不出聲
    let speaker = Speaker::new(Box::new(|_, _| Err(None)), fake_mic().is_some());
    let [clips @ .., him, hush] = clips else {
        return Err("聲音檔不夠".into());
    };
    speech(&speaker, him)?;
    let clips_him: Vec<_> = clips.iter().map(|c| scaled(c, LOUD[1].1)).collect();
    let c = run(
        &speaker,
        &clips_him,
        Duration::from_secs_f32(HIM.0 * 60.0),
        true,
    )?;
    let mut ok = c.cuts.len() as u32 >= HIM.1;
    say(&format!(
        "請你插話：{}；念 {:.0} 秒、停 {} 次（要 {} 次以上）",
        if ok { "過" } else { "沒過" },
        c.spoke.as_secs_f32(),
        c.cuts.len(),
        HIM.1,
    ));
    each(&c);
    speech(&speaker, hush)?;
    let mut once = false;
    for (name, gain, need) in LOUD {
        let clips: Vec<_> = clips.iter().map(|c| scaled(c, gain)).collect();
        let c = run(&speaker, &clips, long, false)?;
        let times = c.hers.get() / c.quiet.get().max(1e-6);
        // 停一次又接回去可以；那次會不會變成問題，這裡沒接聽寫看不出來，要用 App 再放一輪
        let r = if c.cuts.len() > 1 || c.deaf {
            "沒過"
        } else if times < need {
            "這次不算（麥克風幾乎沒收到她的聲音）"
        } else if c.open * 2 <= c.spoke {
            "這次不算（大半時間還沒學會、聽不到插話）"
        } else if c.cuts.len() == 1 {
            once = true;
            "過，但停了 1 次"
        } else {
            "過"
        };
        ok &= r.starts_with('過');
        say(&format!(
            "{name}：{r}；念 {:.0} 秒、其中 {:.0} 秒聽得到插話；停 {}、送出 {}{}；她在念時麥克風是安靜時的 {times:.1} 倍（要 {need}）",
            c.spoke.as_secs_f32(),
            c.open.as_secs_f32(),
            c.cuts.len(),
            c.send,
            if c.deaf { "、連停三次改成念完才聽" } else { "" },
        ));
        say(&format!(
            "  麥克風開了 {:.1} 秒才好{}",
            c.late.unwrap_or_default().as_secs_f32(),
            if c.dead {
                "；開始時有 2 秒以上全是 0"
            } else {
                ""
            },
        ));
        each(&c);
    }
    Ok(match (ok, once) {
        (true, false) => "跑完：都過",
        (true, true) => "跑完：都過；停了 1 次的那種音量，打開的那版 App 要再放一輪",
        (false, _) => "跑完：有沒過或不算的",
    })
}

fn main() {
    let a: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let home = || std::env::home_dir().expect("家目錄");
    let out = (a.first().cloned()).unwrap_or_else(|| home().join("natasha-barge.txt"));
    let minutes: f32 = (a.get(1)).map_or(5.0, |m| m.to_str().unwrap().parse().expect("分鐘"));
    let mut clips = a.get(2..).unwrap_or_default().to_vec();
    if clips.is_empty() {
        let bin = std::env::current_exe().expect("程式在哪");
        let dir = bin.ancestors().nth(2).unwrap().join("Resources");
        clips = (1..=5).map(|i| dir.join(format!("{i}.raw"))).collect();
    }
    let clips: Vec<Vec<u8>> = (clips.iter())
        .map(|p| std::fs::read(p).unwrap_or_else(|e| panic!("{}：{e}", p.display())))
        .collect();
    *OUT.lock().unwrap() = Some(File::create(out).expect("結果檔"));
    // 停止的視窗出不來就不開麥克風；餵檔試流程時不用
    if fake_mic().is_none() || std::env::var_os("VOICE_STOP").is_some() {
        os::open(|| end("沒跑完：按了停止")).unwrap_or_else(|e| end(&format!("沒開麥克風：{e}")));
    }
    std::thread::spawn(|| {
        std::thread::sleep(LONGEST);
        end("沒跑完：滿 30 分鐘");
    });
    match all(&clips, Duration::from_secs_f32(minutes * 60.0)) {
        Err(why) => end(&format!("沒跑完：{why}")),
        Ok(s) => end(s),
    }
}

/// 「正在量，按這裡停止」的視窗、系統音量
#[cfg(target_os = "macos")]
mod os {
    use std::ffi::c_int;
    use std::ptr::{null, NonNull};
    use std::sync::atomic::{AtomicPtr, Ordering};

    use objc2_core_audio::*;
    use objc2_core_foundation::*;

    static SHOWN: AtomicPtr<CFUserNotification> = AtomicPtr::new(std::ptr::null_mut());

    pub fn open(stop: fn() -> !) -> Result<(), String> {
        let text = [super::TITLE, super::TEXT, "停止"].map(CFString::from_str);
        // SAFETY: 系統給的常數；字典活到建好視窗之後
        let (n, err) = unsafe {
            let keys = [
                kCFUserNotificationAlertHeaderKey,
                kCFUserNotificationAlertMessageKey,
                kCFUserNotificationDefaultButtonTitleKey,
            ]
            .map(|k| k.expect("系統的常數"));
            let dict = CFDictionary::from_slices(&keys, &[&*text[0], &*text[1], &*text[2]]);
            let mut err = 0;
            let kind = kCFUserNotificationNoteAlertLevel;
            let dict = Some(dict.as_opaque());
            let n = CFUserNotification::new(None, 0.0, kind, &mut err, dict);
            (n, err)
        };
        let n = match n {
            Some(n) if err == 0 => CFRetained::into_raw(n),
            _ => return Err(format!("停止的視窗出不來（{err}）")),
        };
        SHOWN.store(n.as_ptr(), Ordering::SeqCst);
        std::thread::spawn(move || {
            // 按了、視窗被關掉、等不到都算停
            let n = SHOWN.load(Ordering::SeqCst);
            // SAFETY: 留到程式結束，不會放掉
            unsafe { (*n).receive_response(0.0, &mut 0) };
            stop()
        });
        Ok(())
    }

    /// 視窗不會跟著程式一起收，自己收
    pub fn close() {
        // SAFETY: 同上；沒開過是空的
        if let Some(n) = unsafe { SHOWN.load(Ordering::SeqCst).as_ref() } {
            n.cancel();
        }
    }

    fn get<T: Default>(of: u32, what: u32, scope: u32, element: u32) -> Option<T> {
        let mut at = AudioObjectPropertyAddress {
            mSelector: what,
            mScope: scope,
            mElement: element,
        };
        let (mut size, mut v) = (size_of::<T>() as u32, T::default());
        // SAFETY: 都是這一層的變數，大小照 T
        let r = unsafe {
            AudioObjectGetPropertyData(
                of,
                NonNull::from(&mut at),
                0,
                null(),
                NonNull::from(&mut size),
                NonNull::from(&mut v).cast(),
            )
        };
        (r == 0).then_some(v)
    }

    /// 現在的喇叭開多大聲（0–1）；外接螢幕這類沒有
    pub fn volume() -> Option<f32> {
        const SYSTEM: c_int = kAudioObjectSystemObject;
        let out = kAudioHardwarePropertyDefaultOutputDevice;
        let dev: u32 = get(SYSTEM as u32, out, kAudioObjectPropertyScopeGlobal, 0)?;
        (0..=2).find_map(|e| {
            let vol = kAudioDevicePropertyVolumeScalar;
            get(dev, vol, kAudioObjectPropertyScopeOutput, e)
        })
    }
}

/// 停止的視窗；系統音量沒讀
#[cfg(windows)]
mod os {
    use windows::core::HSTRING;
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_OK, MB_TOPMOST};

    pub fn open(stop: fn() -> !) -> Result<(), String> {
        std::thread::spawn(move || {
            let text = HSTRING::from(format!("{}\n\n按「確定」停止。", super::TEXT));
            // SAFETY: 字活到視窗關掉之後；出不來也算停
            unsafe {
                MessageBoxW(
                    None,
                    &text,
                    &HSTRING::from(super::TITLE),
                    MB_OK | MB_TOPMOST,
                )
            };
            stop()
        });
        Ok(())
    }

    pub fn close() {}

    pub fn volume() -> Option<f32> {
        None
    }
}

/// 別的系統沒有停止的視窗：不開真的麥克風
#[cfg(not(any(target_os = "macos", windows)))]
mod os {
    pub fn open(_: fn() -> !) -> Result<(), String> {
        Err("這個系統還沒做停止的視窗".into())
    }

    pub fn close() {}

    pub fn volume() -> Option<f32> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 停下來那次_分得出是她的聲音還是旁邊的人() {
        let her = |i: usize| 0.1 + 0.08 * (i as f32 * 0.9).sin();
        let him = |i: usize| 0.1 + 0.08 * (i as f32 * 0.37 + 1.0).cos();
        // 她的聲音慢三次才從喇叭傳到麥克風
        let echo: Trace = (3..60)
            .map(|i| [her(i), her(i - 3) * 0.2, her(i - 3)])
            .collect();
        let v = cut(Duration::from_secs(57), &echo);
        assert!(v.like > 0.99, "{}", v.like);
        assert!((v.raw - 0.18).abs() < 0.005 && (v.left - 0.036).abs() < 0.001);
        assert_eq!(v.at, 57.0);
        let other: Trace = (3..60).map(|i| [her(i), him(i), him(i)]).collect();
        let v = cut(Duration::ZERO, &other);
        assert!(v.like < 0.6, "{}", v.like);
        // 剛開始念、沒有聲音：不會算出怪數字
        assert_eq!(cut(Duration::ZERO, &Trace::new()).like, 0.0);
        let none: Trace = (0..60).map(|_| [0.0; 3]).collect();
        assert_eq!(cut(Duration::ZERO, &none).like, 0.0);
    }
}
