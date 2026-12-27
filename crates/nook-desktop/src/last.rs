//! 關掉再開、更新後重開，回到上次的地方：哪一區、哪本書、哪頁 Wiki 的哪一段、哪堂課、哪集影音、晶片頁的哪個檔、LLM 的哪一課、
//! Natasha 欄開著嗎，還有視窗的大小和位置。影音、影片接回來都停著。書讀到哪、上課講到哪、那集聽到哪本來就存在後端。
//! 設定頁「打開 Nook 時」選「到館藏」就只記視窗。寫在這台（last.json），登出就刪。

use std::path::PathBuf;

use gpui_kit::{point, size, App, Bounds, Context, Pixels, Window, WindowBounds};
use nook_core::cache::BookKind;
use serde::{Deserialize, Serialize};

use crate::theme;
use crate::{Root, Section};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Last {
    /// 哪一區（[`Section::title`]）；空的是沒記過
    page: String,
    /// 書的 id、副檔名、書名，和關書要回的那一區
    book: Option<(u64, String, String)>,
    book_from: Option<String>,
    /// Wiki 的頁、那一段的錨點、返回的清單
    wiki: Option<(String, Option<String>)>,
    trail: Vec<String>,
    /// 返回清單裡的頁離開時捲到哪一塊、往下多少
    spots: Vec<(String, usize, f32)>,
    tutor: Option<String>,
    episode: Option<String>,
    study: crate::study::Tab,
    chip: Option<PathBuf>,
    /// LLM 頁開著的課、程式練習的題號
    llm: (Option<String>, Option<String>),
    /// Natasha 欄
    natasha: bool,
    /// Natasha 放大著（`page` 是放大前那頁）
    big: bool,
    /// Natasha 欄畫著的對話是哪一串、叫什麼（換頁接著聊的，不一定是現在這頁那串）
    talk: Option<(Option<String>, String)>,
    win: Option<Win>,
}

/// 視窗：在哪個螢幕、還原後的框（相對那個螢幕）、有沒有放到最大
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Win {
    screen: String,
    at: [f32; 4],
    max: bool,
}

/// 沒有視窗的框夾在螢幕裡：螢幕換小了、換了一台，標題列還是點得到
fn fit(at: [f32; 4], sw: f32, sh: f32) -> [f32; 4] {
    let [x, y, w, h] = at;
    let (w, h) = (w.clamp(480., sw.max(480.)), h.clamp(360., sh.max(360.)));
    let (x, y) = (x.min(sw - w).max(0.), y.min(sh - h).max(0.));
    [x, y, w, h]
}

fn file() -> Option<PathBuf> {
    let d = nook_core::cache::default_dir().ok()?;
    Some(d.parent()?.join("last.json"))
}

/// 截圖、測試指定了要開哪頁：不接也不記
fn off() -> bool {
    ["NOOK_OPEN", "NOOK_SHOT", "NOOK_WINDOW"]
        .iter()
        .any(|k| std::env::var_os(k).is_some())
        && std::env::var_os("NOOK_LAST").is_none()
}

fn load() -> Last {
    let read = || serde_json::from_slice(&std::fs::read(file()?).ok()?).ok();
    if off() {
        return Last::default();
    }
    read().unwrap_or_default()
}

fn save(l: &Last) {
    let Some(p) = file() else { return };
    let tmp = p.with_extension("json.part");
    let done = serde_json::to_vec(l)
        .map_err(std::io::Error::from)
        .and_then(|b| std::fs::write(&tmp, b))
        .and_then(|()| std::fs::rename(&tmp, &p));
    if let Err(e) = done {
        eprintln!("nook: 上次在哪存不進去：{e}");
    }
}

/// 上次的視窗：螢幕還在才照著開，不在就照預設
pub(crate) fn window(cx: &App) -> Option<(gpui_kit::DisplayId, WindowBounds)> {
    let w = load().win?;
    let d =
        (cx.displays().into_iter()).find(|d| d.uuid().is_ok_and(|u| u.to_string() == w.screen))?;
    let screen = d.bounds();
    let [x, y, ww, h] = fit(w.at, screen.size.width.into(), screen.size.height.into());
    let px = gpui_kit::px;
    let at = screen.origin + point(px(x), px(y));
    let b = Bounds::new(at, size(px(ww), px(h)));
    let b = if w.max {
        WindowBounds::Maximized(b)
    } else {
        WindowBounds::Windowed(b)
    };
    Some((d.id(), b))
}

impl Root {
    /// 視窗搬了、改了大小
    pub(crate) fn last_window(&mut self, window: &Window, cx: &App) {
        let f = |p: Pixels| f32::from(p);
        // Windows 縮到工作列是把視窗移到 -32000（實體像素），這時問不出原本有沒有放到最大：留著縮小前的
        if f(window.bounds().origin.x) * window.scale_factor() < -30000. {
            return;
        }
        let (b, max) = match window.window_bounds() {
            WindowBounds::Windowed(b) => (b, false),
            WindowBounds::Maximized(b) => (b, true),
            // 全螢幕（看書、影音）是一時的：留著進去之前的
            WindowBounds::Fullscreen(_) => return,
        };
        let Some(d) = window.display(cx) else { return };
        let Ok(screen) = d.uuid() else { return };
        // Windows 給的是整個桌面的座標，第二個螢幕不是從 0 開始；Mac 本來就相對那個螢幕、原點是 0
        let at = b.origin - d.bounds().origin;
        self.last.win = Some(Win {
            screen: screen.to_string(),
            at: [f(at.x), f(at.y), f(b.size.width), f(b.size.height)],
            max,
        });
    }

    /// 現在在哪寫進檔裡，沒變就不寫。在設定頁時留著進設定前那份（更新從設定頁按，開回來要在原本看的地方）
    pub(crate) fn last_save(&mut self) {
        if off() {
            return;
        }
        if self.api.is_some() && self.page() != Section::Settings {
            let wiki = (self.page() == Section::Wiki && !self.wiki_local())
                .then(|| self.wiki_at())
                .flatten();
            self.last = Last {
                page: self.page().title().into(),
                book: (self.reading.as_ref())
                    .map(|b| (b.id, b.kind.ext().into(), b.title.to_string())),
                book_from: self.book_from.map(|s| s.title().into()),
                trail: if wiki.is_some() {
                    self.wiki_trail().to_vec()
                } else {
                    Vec::new()
                },
                spots: if wiki.is_some() {
                    self.wiki_spots()
                } else {
                    Vec::new()
                },
                wiki,
                tutor: (self.classroom.seat.as_ref()).map(|s| s.tutor.clone()),
                episode: self.media_at().map(|(id, ..)| id),
                study: self.media.study.tab,
                chip: self.chip_path(),
                llm: self.map_at(),
                natasha: self.natasha_open,
                big: self.section == Section::Natasha,
                talk: self.natasha_shows(),
                win: self.last.win.take(),
            };
        }
        if self.last != self.last_saved {
            save(&self.last);
            self.last_saved = self.last.clone();
        }
    }

    /// 登出、金鑰過期：只留視窗
    pub(crate) fn last_forget(&mut self) {
        self.last = Last {
            win: self.last.win.take(),
            ..Default::default()
        };
        self.last_save();
    }

    /// 開 App：接回上次的地方
    pub(crate) fn last_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let l = load();
        (self.last, self.last_saved) = (l.clone(), l.clone());
        self.last_window(window, cx);
        let look = theme::look();
        // 自己重開成新版的不是他關的：設定選「到館藏」也回原頁
        let back = cx.default_global::<crate::Opening>().by_itself.back;
        if off() || !(look.reopen || back) || self.api.is_none() {
            return;
        }
        let find = |t: &str| page_of(t).map(|(s, _)| s);
        // 還沒記過（剛更新到有這功能的版本）：照舊回上次那一區
        let Some((page, big)) = page_of(&l.page) else {
            if let Some((s, big)) = page_of(&look.last) {
                self.go(s, cx);
                if big {
                    self.natasha_zoom(cx);
                }
            }
            return;
        };
        let big = big || l.big;
        // 先把檔裡的地方拿掉，一分鐘後或離開時再記：接回去的那頁會讓 App 當掉時，下次開不會又當一次
        self.last_saved = Last {
            win: l.win.clone(),
            ..Default::default()
        };
        save(&self.last_saved);
        self.natasha_open = l.natasha;
        self.natasha_resume(l.talk);
        if let Some((id, ext, title)) = l.book {
            if let Some(kind) = BookKind::from_ext(&ext) {
                self.open(id, kind, title.into(), None, cx);
                self.last_book = Some(id);
            }
        }
        match page {
            Section::Wiki if l.wiki.is_some() => {
                self.section = page;
                let (slug, anchor) = l.wiki.expect("剛看過");
                self.wiki_back_to(slug, anchor, (l.trail, l.spots), cx);
            }
            Section::Classroom => {
                self.go(page, cx);
                if let Some(t) = l.tutor {
                    self.open_seat(t, cx);
                    self.seat_still();
                }
            }
            Section::Media => {
                self.go(page, cx);
                self.study_go(l.study, cx);
                if let Some(id) = l.episode {
                    self.media_hold(id, window, cx);
                }
            }
            Section::Hot => {
                self.go(page, cx);
                self.video_back(window, cx);
            }
            Section::Chip => {
                self.go(page, cx);
                if let Some(p) = l.chip.filter(|p| p.is_file()) {
                    self.chip_open(p, cx);
                }
            }
            Section::Llm => {
                self.go(page, cx);
                if let Some(k) = l.llm.0 {
                    self.map_back(k, cx);
                }
                self.llm.code.want = l.llm.1;
            }
            _ => self.go(page, cx),
        }
        self.book_from = l.book_from.as_deref().and_then(find);
        if big {
            self.natasha_zoom(cx);
        }
    }
}

/// 記著的區名換回哪一區、要不要放大 Natasha。側欄以前有「Natasha」這頁（#1196 拿掉了），
/// 記著它的舊檔開回館藏、她放大
fn page_of(title: &str) -> Option<(Section, bool)> {
    let s = Section::ALL.into_iter().find(|s| s.title() == title)?;
    Some(if s == Section::Natasha {
        (Section::Library, true)
    } else {
        (s, false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 視窗夾在螢幕裡() {
        let (w, h) = (1440., 900.);
        let ok = [100., 50., 1000., 700.];
        assert_eq!(fit(ok, w, h), ok);
        // 原本在大螢幕：縮進來；在螢幕外：拉回來
        assert_eq!(fit([200., 100., 2000., 1200.], w, h), [0., 0., 1440., 900.]);
        assert_eq!(
            fit([1400., -80., 1000., 700.], w, h),
            [440., 0., 1000., 700.]
        );
    }

    #[test]
    fn 舊檔記著natasha頁_開回館藏放大() {
        assert_eq!(page_of("Natasha"), Some((Section::Library, true)));
        assert_eq!(page_of(Section::Wiki.title()), Some((Section::Wiki, false)));
        assert_eq!(page_of("沒有這頁"), None);
        let l: Last = serde_json::from_str(r#"{"page":"Natasha"}"#).unwrap();
        assert!(!l.big);
    }

    #[test]
    fn 舊檔_壞檔都讀得了() {
        let l: Last = serde_json::from_str(r#"{"page":"Wiki","wiki":["a/b",null]}"#).unwrap();
        assert_eq!(l.wiki, Some(("a/b".into(), None)));
        let back: Last = serde_json::from_slice(&serde_json::to_vec(&l).unwrap()).unwrap();
        assert_eq!(back, l);
    }
}
