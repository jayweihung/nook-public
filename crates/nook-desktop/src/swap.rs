//! 開著的時候，「應用程式」裡的 Nook 被換成新版（[`update::ready`]）：標題列有「重開換新版」那顆，
//! Mac 上沒在用時也自己重開（#1298）。什麼時候算沒在用、驗簽章、重開是 `common-reopen`（跟 qt-app 同一份），
//! 這裡列出做到一半的事（[`half`]）；回到原頁是 last.rs。重開後不會自己開始聽、也不搶到前面。
//! Windows、Linux 不自己重開（問不到電腦多久沒人動，Windows 換版走下載安裝），照舊按那顆。

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use common_reopen::Now;
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::{App, AsyncApp, Context, EntityId, WeakEntity};

use crate::{update, Root, Section};

/// 自己重開時帶的（`ps` 看得到，只放旗標）
const BACK: &str = "--back";
const BEHIND: &str = "--behind";
const ENDED: &str = "--ended";

/// 這次是自己重開的：開第一個視窗時用，之後（關掉視窗再點 Dock）照平常
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Back {
    /// 回原頁，設定選「到館藏」也一樣：不是他要重開的
    pub(crate) back: bool,
    /// 在後面重開的：不要搶到前面
    pub(crate) behind: bool,
    /// 重開前按過「結束」：這次也不自己開始聽
    pub(crate) ended: bool,
}

impl Back {
    pub(crate) fn from_args(args: impl Iterator<Item = String>) -> Back {
        args.fold(Back::default(), |b, a| Back {
            back: b.back || a == BACK,
            behind: b.behind || a == BEHIND,
            ended: b.ended || a == ENDED,
        })
    }

    fn args(self) -> Vec<&'static str> {
        [
            (self.back, BACK),
            (self.behind, BEHIND),
            (self.ended, ENDED),
        ]
        .into_iter()
        .filter_map(|(on, a)| on.then_some(a))
        .collect()
    }
}

/// 看一個打過字的框：框還在、還有字
type Left = Box<dyn Fn(&App) -> bool>;

thread_local! {
    static LAST: Cell<Instant> = Cell::new(Instant::now());
    static DOING: Cell<usize> = const { Cell::new(0) };
    static TYPED: RefCell<Vec<(EntityId, Left)>> = const { RefCell::new(Vec::new()) };
}

/// 有人在用：從現在重新算
pub(crate) fn touch() {
    LAST.set(Instant::now());
}

/// 開著系統的選檔、存檔視窗，或正在存：拿著這個就不自己重開
pub(crate) struct Doing(());

pub(crate) fn doing() -> Doing {
    DOING.set(DOING.get() + 1);
    Doing(())
}

/// 選檔、存檔的鈕按下去先問這個：已經開著一個（可能被蓋在後面），就把它拿到最前面，不再多開（None）
pub(crate) fn picker() -> Option<Doing> {
    #[cfg(target_os = "macos")]
    if front_picker() {
        return None;
    }
    Some(doing())
}

/// Windows 的選檔視窗開著時，後面那個按不到，不用擋
#[cfg(target_os = "macos")]
fn front_picker() -> bool {
    use objc2_app_kit::{NSApplication, NSSavePanel};
    let Some(main) = objc2::MainThreadMarker::new() else {
        return false; // 測試不在主執行緒跑，那裡沒有視窗
    };
    // 選檔的 NSOpenPanel 也是一種 NSSavePanel
    let all = NSApplication::sharedApplication(main).windows();
    let open = (all.iter()).find(|w| w.isVisible() && w.downcast_ref::<NSSavePanel>().is_some());
    if let Some(w) = &open {
        w.makeKeyAndOrderFront(None);
    }
    open.is_some()
}

impl Drop for Doing {
    fn drop(&mut self) {
        DOING.set(DOING.get() - 1);
        touch();
    }
}

/// 開 App 時叫一次：看按鍵、滑鼠、捲動，記下他打過字的框
pub(crate) fn start(cx: &mut App) {
    touch();
    #[cfg(target_os = "macos")]
    watch_input();
    listen(cx);
}

/// 書、影片是網頁，按鍵和捲動不經過 gpui；在 App 收到事件的地方看，選單快捷鍵也看得到。只記時間，不看按了什麼
#[cfg(target_os = "macos")]
fn watch_input() {
    use objc2_app_kit::{NSEvent, NSEventMask as M};
    let seen = block2::RcBlock::new(|e: std::ptr::NonNull<NSEvent>| {
        touch();
        e.as_ptr()
    });
    let mask =
        M::KeyDown | M::LeftMouseDown | M::RightMouseDown | M::OtherMouseDown | M::ScrollWheel;
    // SAFETY: 回的就是收到的那個事件。App 開著就一直看，不拿掉
    std::mem::forget(unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &seen) });
}

/// 記下每個他打過字的框（程式填的字不算）；之後建的框都看得到
fn listen(cx: &mut App) {
    macro_rules! each {
        ($t:ty) => {
            cx.observe_new::<$t>(|_, _, cx| {
                cx.subscribe_self(|_, e: &InputEvent, cx| {
                    let InputEvent::Change = e else { return };
                    let (id, me) = (cx.entity_id(), cx.weak_entity());
                    TYPED.with_borrow_mut(|v| {
                        if v.iter().all(|(i, _)| *i != id) {
                            let left = move |cx: &App| {
                                me.upgrade().is_some_and(|e| {
                                    let e = e.read(cx);
                                    !e.value().trim().is_empty()
                                        && !finds(e.presentation().placeholder())
                                })
                            };
                            v.push((id, Box::new(left)));
                        }
                    });
                })
                .detach();
            })
            .detach();
        };
    }
    each!(InputState);
    each!(TextareaState);
}

/// 有打了字、還沒送出或還沒存的框（寫程式的框邊打邊存在這台，不算）
fn typing(cx: &App) -> bool {
    TYPED.with_borrow(|v| v.iter().any(|(_, left)| left(cx)))
}

/// 找東西的框照提示字認（重打一次就有）。認不出來的當作打到一半，只留那顆
fn finds(hint: &str) -> bool {
    ["搜尋", "找", "在這頁找", crate::anna::SEARCH_HINT]
        .iter()
        .any(|h| hint.starts_with(h))
}

/// 做到一半的事：重開會不見、會斷掉，或回不到原處的。回是哪一件；沒有就是 None。
/// 停在哪頁、哪本書、哪一集幾分幾秒、講到哪一張本來就記著，不算；按了就送的（劃線、答題）頂多幾十秒，
/// 10 分鐘沒動早就送完了，也不算
pub(crate) fn half(r: &Root, cx: &App) -> Option<&'static str> {
    let page = r.page();
    [
        (typing(cx), "框裡有字"),
        (r.ink_kept(cx), "手寫板上有字"),
        (
            r.reading.as_ref().is_some_and(|b| b.noting),
            "書上的筆記寫到一半",
        ),
        (r.reading.as_ref().is_some_and(|b| b.unsaved), "劃線沒存到"),
        (r.reading.as_ref().is_some_and(|b| b.fetching()), "書在下載"),
        (DOING.get() > 0, "在選檔或存檔"),
        (r.signing_in, "在登入"),
        (r.settings.downloading(), "在下載新版"),
        // 另外開的視窗不還原
        (cx.windows().len() > 1, "開著別的視窗"),
        (r.natasha.half(), "Natasha 在聊、在回或在念"),
        (r.local_half(cx), "這台的 Natasha 有問答"),
        (r.lesson_half(), "老師在講、在答或在聽"),
        (r.classroom_half(), "小考或核可做到一半"),
        (r.game_half(), "隊伍改了還沒存"),
        (r.media_loud() || r.media_drill(), "在播或在練聽寫"),
        (!r.media.unsaved.is_empty(), "聽到哪沒存到"),
        (r.media.study.half(), "在做聽力測驗"),
        (
            r.hot.as_ref().is_some_and(|h| h.video_plays()),
            "熱門的影片在播",
        ),
        (
            r.wiki.speaker.as_ref().is_some_and(|s| s.speaking()),
            "在念 Wiki",
        ),
        (r.classroom.anim.is_some(), "開著老師的動畫"),
        (r.words_half(), "開著單字卡"),
        (
            r.podcasts.is_some() || r.anna.is_some() || r.wiki_queue.is_some(),
            "開著對話框",
        ),
        (r.upload.as_ref().is_some_and(|u| u.half()), "在上傳書"),
        // 這兩個切到別頁也算
        (r.chip_kept(), "晶片頁有還沒存的"),
        (r.llm_kept(), "LLM 頁有還沒存的"),
        (page == Section::Chip && r.chip_half(), "晶片頁做到一半"),
        (page == Section::Llm && r.llm_half(), "LLM 頁做到一半"),
        // last.rs 沒記的地方，重開回不去
        (r.on_local(), "在看這台的 Wiki"),
        (page == Section::Settings, "在設定頁"),
        (
            page == Section::Library
                && r.reading.is_none()
                && (r.mine.is_some() || r.catalog.shown || r.wiki_src.tab.is_some()),
            "在館藏的別的分頁",
        ),
    ]
    .into_iter()
    .find_map(|(on, what)| on.then_some(what))
}

/// 測試版平常不自己重開：`open` 不帶環境變數，會開成接正式站的。實跑時 debug build 給 `NOOK_REOPEN=<倍>`，
/// 1 秒當幾秒算；回 0 是不重開
fn pace() -> u32 {
    if !cfg!(debug_assertions) {
        return 1;
    }
    (std::env::var("NOOK_REOPEN").ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

/// 知道換過之後：每分鐘看一次，沒在用就重開。只試一次，不成就留著那顆
pub(crate) fn alone(cx: &mut Context<Root>) {
    let pace = pace();
    let Some(app) = update::bundle().filter(|_| cfg!(target_os = "macos") && pace > 0) else {
        return;
    };
    let since = Instant::now();
    cx.spawn(async move |r, cx| {
        let bg = cx.background_executor().clone();
        loop {
            bg.timer(Duration::from_secs(60) / pace).await;
            match free(&r, since, pace, cx) {
                None => return,
                Some(false) => continue,
                Some(true) => {}
            }
            let a = app.clone();
            // 驗要一兩秒，這段他可能剛好按下去：再問一次
            let whole = bg.spawn(async move { common_reopen::intact(&a) }).await;
            if !whole || free(&r, since, pace, cx) != Some(true) {
                continue;
            }
            let _ = r.update(cx, |r, cx| {
                let front = cx.active_window().is_some();
                let back = Back {
                    back: true,
                    behind: !front,
                    ended: r.chat_ended,
                };
                match common_reopen::again(&app, front, &back.args()) {
                    Ok(()) => cx.quit(),
                    Err(e) => eprintln!("nook: 沒在用、要換新版，重開不了：{e}"),
                }
            });
            return;
        }
    })
    .detach();
}

/// 他自己要換新版（按「重開換新版」、關了視窗再點 Dock、從安裝檔開到舊的）：`app` 是要開的那份，None 是自己。
/// Mac 打包好的走跟自己重開同一段：gpui 的 `restart` 叫 `open` 沒帶 `-n`，偶爾關掉就沒開回來（#1450）。
/// 要開的那份已經在跑（從安裝檔又點了一次）：照 gpui 的，把它叫到前面，不多開一份。其他系統、測試版也照 gpui 的
pub(crate) fn by_hand(app: Option<PathBuf>, ended: bool, cx: &mut App) {
    let packed = cfg!(target_os = "macos") && !cfg!(debug_assertions);
    let there = app.as_deref().is_some_and(running);
    let to = app.clone().or_else(update::bundle);
    if let Some(to) = to.filter(|_| packed && !there) {
        let back = Back {
            ended,
            ..Back::default()
        };
        match common_reopen::again(&to, true, &back.args()) {
            Ok(()) => return cx.quit(),
            Err(e) => eprintln!("nook: 要換新版，重開不了：{e}"),
        }
    }
    if let Some(to) = app {
        cx.set_restart_path(to);
    }
    cx.restart();
}

/// 這一份 `.app` 有沒有在跑（看執行檔在不在它裡面）；問不到當有，寧可照舊也不要開成兩份
fn running(app: &Path) -> bool {
    let list = Command::new("/bin/ps").args(["-axo", "comm="]).output();
    list.map_or(true, |o| {
        !o.status.success()
            || runs(
                &String::from_utf8_lossy(&o.stdout),
                &app.join("Contents/MacOS"),
            )
    })
}

fn runs(list: &str, dir: &Path) -> bool {
    list.lines().any(|l| Path::new(l.trim()).starts_with(dir))
}

/// 現在可不可以自己重開；視窗關了是 None（點 Dock 再開時本來就會換新版）
fn free(r: &WeakEntity<Root>, since: Instant, pace: u32, cx: &mut AsyncApp) -> Option<bool> {
    // 全螢幕自己一個桌面，重開回不去
    let full = cx.update(|cx| {
        (cx.windows().into_iter()).any(|w| {
            w.update(cx, |_, w, _| w.is_fullscreen())
                .unwrap_or_default()
        })
    });
    r.update(cx, |r, cx| {
        let what = full.then_some("全螢幕").or_else(|| half(r, cx));
        // 做完、念完、播完之後再算 10 分鐘
        if what.is_some() {
            touch();
        }
        let now = Now {
            front: cx.active_window().is_some(),
            app: LAST.get().elapsed() * pace,
            machine: common_reopen::unused().map(|d| d * pace),
            swapped: since.elapsed() * pace,
            busy: what.is_some(),
        };
        #[cfg(debug_assertions)]
        eprintln!("nook: 換新版 {now:?} {what:?} → {}", now.ok());
        now.ok()
    })
    .ok()
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Once;

    use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};

    use super::*;

    // 從安裝檔又點一次、正式那份開著：要認得出來，不然多開一份、兩份一起聽
    #[test]
    fn 要開的那份在不在跑() {
        let list = "/sbin/launchd\n/Volumes/Nook/Nook.app/Contents/MacOS/nook\n/Applications/Nook.app/Contents/MacOS/nook\n";
        let at = |app: &str| runs(list, &Path::new(app).join("Contents/MacOS"));
        assert!(at("/Applications/Nook.app") && at("/Volumes/Nook/Nook.app"));
        assert!(!at("/Users/a/Applications/Nook.app") && !at("/Applications/Nook"));
        #[cfg(target_os = "macos")]
        {
            // 真的問一次系統：正在跑的這支測試找得到自己（CI 的沙箱不准叫 ps，叫不動就略過）
            let me = std::env::current_exe().unwrap();
            if let Ok(out) = Command::new("/bin/ps").args(["-axo", "comm="]).output() {
                let list = String::from_utf8_lossy(&out.stdout);
                assert!(!out.status.success() || runs(&list, me.parent().unwrap()));
            }
        }
    }

    /// 要重開都走 [`by_hand`]：直接叫 gpui 的 `restart`，Mac 上偶爾關掉就沒開回來（#1450）
    #[test]
    fn 重開只走_by_hand() {
        fn count(d: &Path, call: &str) -> usize {
            let all = std::fs::read_dir(d).unwrap().flatten();
            all.map(|e| match e.path() {
                p if p.is_dir() => count(&p, call),
                p => std::fs::read_to_string(p).map_or(0, |s| s.matches(call).count()),
            })
            .sum()
        }
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        assert_eq!(count(&src, concat!("cx.", "restart()")), 1);
    }

    /// 整個 App 的狀態，沒登入、不碰這台真的檔：不連網、不開網頁、不畫（沒有顯示卡的機器也跑得了）
    pub(crate) fn root(cx: &mut TestAppContext) -> (Entity<Root>, &mut VisualTestContext) {
        static ENV: Once = Once::new();
        ENV.call_once(|| {
            for (k, v) in [
                ("NOOK_TOKEN", "x"),
                ("NOOK_NO_LOGIN", "1"),
                ("NOOK_WINDOW", "x"),
            ] {
                std::env::set_var(k, v);
            }
        });
        cx.update(|cx| {
            gpui_kit::init(cx);
            listen(cx);
        });
        let cx = cx.add_empty_window();
        let r = cx.update(|w, cx| cx.new(|cx| Root::new(w, cx)));
        (r, cx)
    }

    pub(crate) fn what(r: &Entity<Root>, cx: &mut VisualTestContext) -> Option<&'static str> {
        r.read_with(cx, half)
    }

    /// 登入著（假金鑰）、連不上後端：送什麼都失敗
    pub(crate) fn offline(r: &Entity<Root>, cx: &mut VisualTestContext) {
        let key = nook_core::api::Token("x".into());
        let c = nook_core::api::Client::new("http://127.0.0.1:1", Some(key)).unwrap();
        r.update(cx, |r, _| r.api = Some(std::sync::Arc::new(c)));
    }

    /// 打到一半的字要留著：他打的算、程式填的不算，找東西的框不算，清空或框沒了就不算
    #[gpui_kit::test]
    fn unsent_words_keep_it_open(cx: &mut TestAppContext) {
        let (r, cx) = root(cx);
        assert_eq!(what(&r, cx), None, "剛開、沒做什麼");
        let make = |hint: &'static str, cx: &mut VisualTestContext| {
            cx.update(|w, cx| cx.new(|cx| InputState::new(w, cx).placeholder(hint)))
        };
        for hint in [
            "搜尋 Wiki",
            "找書名或作者",
            "在這頁找",
            crate::anna::SEARCH_HINT,
        ] {
            let find = make(hint, cx);
            find.update_in(cx, |s, w, cx| s.replace("晶片", w, cx));
            assert_eq!(what(&r, cx), None, "{hint}");
        }
        let ask = make("跟 Natasha 說…", cx);
        ask.update_in(cx, |s, w, cx| s.set_value("App 填的", w, cx));
        assert_eq!(what(&r, cx), None);
        ask.update_in(cx, |s, w, cx| s.replace("他打的", w, cx));
        assert_eq!(what(&r, cx), Some("框裡有字"));
        ask.update_in(cx, |s, w, cx| s.set_value("", w, cx));
        assert_eq!(what(&r, cx), None, "送出後清空");
        ask.update_in(cx, |s, w, cx| s.replace("再打", w, cx));
        assert_eq!(what(&r, cx), Some("框裡有字"));
        drop(ask);
        cx.run_until_parked();
        assert_eq!(what(&r, cx), None, "框關掉了");
    }

    /// 做到一半的擋著，收掉就不擋（Natasha 那邊的在 natasha.rs）
    #[gpui_kit::test]
    fn half_done_things_keep_it_open(cx: &mut TestAppContext) {
        let (r, cx) = root(cx);
        type Edit = fn(&mut Root);
        fn seat(r: &mut Root) -> &mut crate::lesson::Seat {
            r.section = Section::Classroom;
            r.classroom.seat.get_or_insert_default()
        }
        let cases: [(&str, Edit, Edit); 13] = [
            ("在登入", |r| r.signing_in = true, |r| r.signing_in = false),
            (
                "老師在講、在答或在聽",
                |r| r.classroom.unsaid = Some("沒送成的".into()),
                |r| r.classroom.unsaid = None,
            ),
            (
                "老師在講、在答或在聽",
                |r| seat(r).hand.asking = true,
                |r| seat(r).hand.asking = false,
            ),
            (
                "老師在講、在答或在聽",
                |r| seat(r).answering = true,
                |r| seat(r).answering = false,
            ),
            (
                "老師在講、在答或在聽",
                |r| seat(r).wait = true,
                |r| seat(r).wait = false,
            ),
            (
                "老師在講、在答或在聽",
                |r| seat(r).unsaved = true,
                |r| seat(r).unsaved = false,
            ),
            // 在哪一頁都算
            (
                "晶片頁有還沒存的",
                |r| {
                    let e = "連不上".into();
                    r.chip.jr.failed.insert("q".into(), e);
                },
                |r| {
                    let e = nook_core::journey::NOT_NUMBER.into();
                    r.chip.jr.failed.insert("q".into(), e);
                },
            ),
            (
                "LLM 頁有還沒存的",
                |r| {
                    let e = "連不上".into();
                    r.llm.jr.failed.insert("q".into(), e);
                },
                |r| r.llm.jr.failed.clear(),
            ),
            (
                "晶片頁做到一半",
                |r| (r.section, r.chip.jr.open) = (Section::Chip, true),
                |r| r.chip.jr.open = false,
            ),
            (
                "LLM 頁做到一半",
                |r| (r.section, r.llm.jr.open) = (Section::Llm, true),
                |r| r.llm.jr.open = false,
            ),
            (
                "在設定頁",
                |r| r.section = Section::Settings,
                |r| r.section = Section::Library,
            ),
            (
                "在館藏的別的分頁",
                |r| r.catalog.shown = true,
                |r| r.catalog.shown = false,
            ),
            (
                "在館藏的別的分頁",
                |r| r.wiki_src.tab = Some("repo"),
                |r| r.wiki_src.tab = None,
            ),
        ];
        for (name, on, off) in cases {
            r.update(cx, |r, _| on(r));
            assert_eq!(what(&r, cx), Some(name));
            r.update(cx, |r, _| off(r));
            assert_eq!(what(&r, cx), None, "{name}：收掉了");
        }
        let picking = doing();
        assert_eq!(what(&r, cx), Some("在選檔或存檔"));
        drop(picking);
        assert_eq!(what(&r, cx), None);
        cx.add_empty_window();
        assert_eq!(what(&r, cx), Some("開著別的視窗"));
    }

    #[test]
    fn a_book_still_coming_down_counts_but_a_failed_one_does_not() {
        assert!(crate::loading(crate::OPENING) && crate::loading("下載中 3 MB"));
        assert!(!crate::loading("連不上，書還在"));
    }

    /// 自己重開的不搶前面、不自己開始聽（重開前按過「結束」的帶過來）；平常開的什麼都沒帶
    #[gpui_kit::test]
    fn comes_back_without_listening(cx: &mut TestAppContext) {
        let args = |b: Back| Back::from_args(b.args().into_iter().map(str::to_owned));
        let all = Back {
            back: true,
            behind: true,
            ended: true,
        };
        assert_eq!(args(all), all);
        assert_eq!(args(Back::default()), Back::default());
        assert_eq!(
            Back::from_args(["nook".to_owned()].into_iter()),
            Back::default()
        );
        cx.update(|cx| cx.default_global::<crate::Opening>().by_itself = all);
        let (r, cx) = root(cx);
        r.read_with(cx, |r, _| assert!(r.chat_ended && !r.natasha.half()));
    }
}
