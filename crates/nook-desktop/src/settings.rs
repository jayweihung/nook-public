//! 設定頁（#539，跟手機版一樣）：這支 App 的版本、網站上的新版、QuarkTech 帳號。
//! 版號和 sha256 在 nook-core 核；下載到「下載」資料夾讓站長自己換，App 不動自己的檔。

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Disableable, Icon, IconName, Sizable};
use gpui_kit::{div, prelude::*, rgb, AnyElement, Context, FontWeight, Role, SharedString};
use nook_core::api::{ApiError, AppRelease, Client, APP_MAC};
use nook_core::look::{themes, Figure, Look, Mode, TextSize, Theme, ZOOM_MAX, ZOOM_MIN};

use crate::media::BLEED;
use crate::theme::{self, px, tx, Tokens};
use crate::ui;
use crate::{update, Root, Shelf, MOD};

/// 0.1.<commit 數>+<sha 前 7 碼>（build.rs）。畫面不寫（sha 對使用者沒意義）；留在執行檔裡給出版腳本核
/// 編到的是不是這個 commit（scripts/mac-dmg.sh），`#[used]` 才不會被最佳化拿掉
#[used]
static VERSION: &str = env!("NOOK_VERSION");
/// commit 數，跟網站版號第三段比
pub(crate) const BUILD: &str = env!("NOOK_BUILD");
/// 網站上這台的平台；Windows 還沒出安裝檔
const PLATFORM: Option<&str> = if cfg!(target_os = "macos") {
    Some(APP_MAC)
} else {
    None
};

#[derive(Default)]
pub(crate) struct Settings {
    /// 網站上比這支新的那版
    up: Option<AppRelease>,
    /// 這版改了什麼：展開看全部
    more: bool,
    /// 查的結果、下載的結果
    note: Option<SharedString>,
    /// 上次查新版的時間
    checked: Option<Instant>,
    /// 下載過的書：幾本、多少 byte
    books: (usize, u64),
    /// 清書出的錯
    books_note: Option<SharedString>,
    /// 按了「清掉」，等再按一次
    clearing: bool,
    /// 下載中：已經拿到幾個 byte
    got: Option<Arc<AtomicU64>>,
    /// 磁碟上這一份已經是新版，重開就是（標題列也放按鈕）
    pub(crate) ready: bool,
    /// 重新連結到哪了（還沒登入時寫在登入畫面那行）
    pub(crate) link: Option<SharedString>,
}

/// 更新說明先看幾行
const CHANGES: usize = 3;

fn newer(v: &AppRelease, build: &str) -> bool {
    v.build() > build.parse().unwrap_or(0)
}

/// 開著 App 時多久自己查一次新版
const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);
/// 還在問有沒有新版：等太久時換一句（見畫的地方）
const CHECKING: &str = "查新版中…";

/// 快速鍵：按什麼、做什麼（全域的同 main.rs 的 bind_keys，書裡的同 reader.js）
fn keys() -> [(String, &'static str); 14] {
    let hold = if cfg!(target_os = "macos") {
        "⌥空白鍵"
    } else {
        "Ctrl+空白鍵"
    };
    [
        (
            format!("{MOD}1～{MOD}7"),
            "切到館藏、影音、Wiki、熱門、教室、晶片、LLM",
        ),
        (format!("{MOD},"), "設定"),
        (format!("{MOD}\\"), "打開、收起 Natasha"),
        (format!("按住 {hold}"), "跟 Natasha 說話，放開送出"),
        (format!("{MOD}+　{MOD}-　{MOD}0"), "放大、縮小、還原"),
        ("←　→".into(), "書：上一頁、下一頁"),
        (format!("{MOD}[　{MOD}]"), "書：返回、前往剛才看的位置"),
        ("↑　↓　空白鍵".into(), "書：往上、往下（一次一頁時是翻頁）"),
        ("T".into(), "書：目錄"),
        (format!("{MOD}F　{MOD}G"), "書、Wiki：在這頁找字、下一處"),
        ("F".into(), "書：全螢幕（Esc 離開）"),
        ("B".into(), "書：加、拿掉書籤"),
        ("+　-".into(), "書：書頁放大、縮小"),
        ("Esc".into(), "書：收起目錄、搜尋、選單"),
    ]
}

/// 給 Natasha 看的設定頁（#1196）：只有頁名和選項名稱。帳號、金鑰、伺服器位址、電腦路徑、選了什麼都不送
pub(crate) fn seen() -> Vec<String> {
    let mut out: Vec<String> = [
        "設定",
        "版本：這台裝的、改動紀錄、重開換新版",
        "外觀：深淺色、深色主題、淺色主題",
        "大小：字大小、縮放",
        "開啟和通知：打開 Nook 時、熱門的通知",
        "Natasha：把回覆念出來、人物",
        "下載的書：清掉",
        "帳號：登入、重新連結、登出",
    ]
    .map(String::from)
    .into();
    let what: Vec<&str> = keys().iter().map(|(_, w)| *w).collect();
    out.push(format!("快速鍵：{}", what.join("、")));
    out
}

fn mb(n: u64) -> String {
    format!("{:.1} MB", n as f64 / 1048576.)
}

/// 寫檔的同時記下寫了多少（畫面的百分比）
struct Counted(File, Arc<AtomicU64>);

impl Write for Counted {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let n = self.0.write(b)?;
        self.1.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// 背景跑：先寫 .part，sha256 對了才改成正式檔名；斷掉、對不上就刪掉
fn download(
    api: &Client,
    platform: &str,
    v: &AppRelease,
    dir: &Path,
    got: Arc<AtomicU64>,
) -> Result<PathBuf, String> {
    // 版號 nook-core 核過，只有數字和點
    let path = dir.join(format!("Nook-{}.dmg", v.version));
    let part = path.with_extension("dmg.part");
    let save = |e: io::Error| format!("存不進「下載」資料夾：{e}");
    let mut out = Counted(File::create(&part).map_err(save)?, got);
    let done = api
        .download_app(platform, v, &mut out)
        .map_err(|e| format!("下載失敗：{e}"))
        .and_then(|()| out.0.sync_all().map_err(save));
    drop(out);
    let done = done.and_then(|()| std::fs::rename(&part, &path).map_err(save));
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done.map(|()| path)
}

/// 重開成磁碟上的新版（設定頁、標題列）；`ended` 是按過「結束」，帶過去就不會重開後自己開始聽
pub(crate) fn restart_button(id: &'static str, ended: bool) -> Button {
    Button::new(id)
        .primary()
        .small()
        .label("重開換新版")
        .on_click(move |_, _, cx| crate::swap::by_hand(None, ended, cx))
}

/// 一組設定：小標題，下面一張卡
pub(crate) fn group(title: &'static str) -> gpui_kit::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(ui::heading(title))
}

pub(crate) fn card(t: &Tokens) -> gpui_kit::Div {
    ui::card(t).flex().flex_col()
}

/// 卡裡的一列：左邊說明、右邊控制項；第一列上面不畫線
pub(crate) fn row(t: &Tokens, first: bool) -> gpui_kit::Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.))
        // 分隔線跟字對齊，不頂到卡片邊
        .mx(px(16.))
        .min_h(px(56.))
        .py(px(10.))
        .when(!first, |d| d.border_t_1().border_color(rgb(t.line)))
}

fn label(title: &'static str, note: Option<&'static str>, t: &Tokens) -> gpui_kit::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(title)
        .children(note.map(|n| div().text_size(tx(12.)).text_color(rgb(t.muted)).child(n)))
}

/// 卡片裡的凹槽：底用頁面色，跟卡片分得開
fn well(t: &Tokens) -> gpui_kit::Div {
    ui::well(t).bg(rgb(t.bg))
}

/// 幾個選一個
fn segments<V: Copy + PartialEq + 'static, const N: usize>(
    id: &'static str,
    items: [(&'static str, V); N],
    now: V,
    set: fn(&mut Look, V),
    t: &Tokens,
    cx: &mut Context<Root>,
) -> gpui_kit::Div {
    well(t).children(items.into_iter().enumerate().map(|(i, (name, v))| {
        ui::tab((id, i), name, v == now, t)
            .on_click(cx.listener(move |r, _, w, cx| r.set_look(|l| set(l, v), w, cx)))
    }))
}

/// 一個主題的小樣：底色、一行字、五個顏色
fn theme_card(x: &'static Theme, on: bool, t: &Tokens, cx: &mut Context<Root>) -> impl IntoElement {
    let c = &x.t;
    div()
        .id(x.key)
        .w(px(116.))
        .p(px(4.))
        .rounded(px(crate::ui::CARD_R))
        .cursor_pointer()
        .when(!on, |d| d.hover(|d| d.bg(rgb(t.hover))))
        .role(Role::RadioButton)
        .aria_label(x.name)
        .on_click(cx.listener(move |r, _, w, cx| r.set_look(|l| l.pick(x.key), w, cx)))
        .child(
            div()
                .relative()
                .h(px(44.))
                .px(px(9.))
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(6.))
                .rounded(px(crate::ui::R))
                .border_1()
                .border_color(rgb(c.line))
                .bg(rgb(c.bg))
                .child(div().w(px(42.)).h(px(3.)).rounded_full().bg(rgb(c.fg)))
                .child(
                    div().flex().gap(px(5.)).children(
                        [c.series1, c.series5, c.series3, c.series4, c.series2]
                            .map(|s| div().size(px(7.)).rounded_full().bg(rgb(s))),
                    ),
                )
                // 選到的：右上角一個勾
                .when(on, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(5.))
                            .right(px(5.))
                            .size(px(16.))
                            .rounded_full()
                            .bg(rgb(t.accent))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(rgb(t.on_accent))
                            .child(Icon::new(IconName::Check).size(px(11.))),
                    )
                }),
        )
        .child(
            div()
                .pt(px(6.))
                .pb(px(2.))
                .text_size(tx(12.))
                .text_center()
                .truncate()
                .text_color(rgb(if on { t.fg } else { t.muted }))
                .when(on, |d| d.font_weight(FontWeight::MEDIUM))
                .child(x.name),
        )
}

impl Settings {
    /// 新版的安裝檔下載到一半（swap.rs）
    pub(crate) fn downloading(&self) -> bool {
        self.got.is_some()
    }
}

impl Root {
    /// 登出、過期、換帳號：下次打開再查一次（下載中的讓它下載完）
    pub(crate) fn settings_reset(&mut self) {
        self.settings.link = None;
        self.settings.up = None;
        self.settings.note = None;
        self.settings.checked = None;
        // 收掉帳號時書也會清掉：不要還寫著幾本
        self.settings.books = (0, 0);
        self.settings.books_note = None;
        self.settings.clearing = false;
        self.links = Default::default();
        self.wiki_src_reset();
    }

    /// 打開設定頁：還沒查過才查；算下載的書佔多少
    pub(crate) fn settings_opened(&mut self, cx: &mut Context<Self>) {
        let s = &mut self.settings;
        s.books = crate::web::books().map_or((0, 0), |b| b.usage());
        s.clearing = false;
        if s.up.is_none() && s.note.is_none() && s.got.is_none() {
            self.check_update(cx);
        }
        self.links_load(cx);
    }

    /// 每分鐘問一次：登入了、離上次查超過 6 小時就自己查，有新版側欄的「設定」亮一個點
    pub(crate) fn update_tick(&mut self, cx: &mut Context<Self>) {
        if !self.settings.ready {
            cx.spawn(async move |this, cx| {
                let ready = cx.background_executor().spawn(async { update::ready() });
                if ready.await {
                    let _ = this.update(cx, |r, cx| {
                        r.settings.ready = true;
                        crate::swap::alone(cx);
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        let s = &self.settings;
        if s.got.is_none() && s.checked.is_none_or(|t| t.elapsed() > CHECK_EVERY) {
            self.check_update(cx);
        }
    }

    pub(crate) fn has_update(&self) -> bool {
        self.settings.up.is_some() || self.settings.ready
    }

    fn clear_books(&mut self, cx: &mut Context<Self>) {
        let keep = self.reading.as_ref().map(|b| b.id);
        let s = &mut self.settings;
        s.clearing = false;
        if let Some(b) = crate::web::books() {
            s.books_note = b
                .clear_but(keep)
                .err()
                .map(|e| format!("清不掉：{e}").into());
            s.books = b.usage();
        }
        cx.notify();
    }

    fn check_update(&mut self, cx: &mut Context<Self>) {
        let (Some(api), Some(platform)) = (self.api.clone(), PLATFORM) else {
            return;
        };
        self.settings.checked = Some(Instant::now());
        self.settings.up = None;
        self.settings.note = Some(CHECKING.into());
        let n = self.wait("update", cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.app_latest(platform) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || !r.newest("update", n) || r.settings.got.is_some() {
                    return;
                }
                r.settings.note = Some(match got {
                    Ok(v) if newer(&v, BUILD) => {
                        r.settings.up = Some(v);
                        r.settings.note = None;
                        cx.notify();
                        return;
                    }
                    Ok(v) => format!("已經是最新版（網站上是 {}）", v.version).into(),
                    Err(ApiError::Http(404)) => "網站還沒有電腦版的安裝檔".into(),
                    Err(ApiError::Unauthorized) => {
                        r.expired();
                        cx.notify();
                        return;
                    }
                    Err(e) => format!("查不到新版：{e}").into(),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn download_update(&mut self, cx: &mut Context<Self>) {
        let (Some(api), Some(platform), Some(v)) =
            (self.api.clone(), PLATFORM, self.settings.up.clone())
        else {
            return;
        };
        if self.settings.got.is_some() {
            return;
        }
        let Some(dir) = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Downloads")) else {
            return;
        };
        let got = Arc::new(AtomicU64::new(0));
        self.settings.got = Some(got.clone());
        self.settings.note = None;
        cx.notify();
        // 下載中每半秒重畫百分比
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let on = this.update(cx, |r, cx| {
                cx.notify();
                r.settings.got.is_some()
            });
            if !matches!(on, Ok(true)) {
                break;
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move { download(&api, platform, &v, &dir, got) })
                .await;
            let _ = this.update(cx, |r, cx| {
                r.settings.got = None;
                r.settings.note = Some(match done {
                    Ok(path) => {
                        r.settings.up = None;
                        cx.reveal_path(&path);
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        format!("下載好了：打開「下載」裡的 {name}，把 Nook 換成新的，再重開 Nook")
                            .into()
                    }
                    Err(e) => e.into(),
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn settings_view(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("settings")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .mx(px(-BLEED))
            .px(px(BLEED))
            .child(
                div()
                    .max_w(px(760.))
                    .pb(px(32.))
                    .flex()
                    .flex_col()
                    .gap(px(32.))
                    .child(
                        group("版本").child(
                            card(t)
                                .child(
                                    row(t, true)
                                        .child(label("這台裝的", None, t))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(8.))
                                                .child(
                                                    Button::new("whatsnew-open")
                                                        .ghost()
                                                        .small()
                                                        .label("改動紀錄")
                                                        .on_click(cx.listener(|r, _, w, cx| {
                                                            r.open_whats_new(w, cx)
                                                        })),
                                                )
                                                .child(
                                                    div()
                                                        .text_color(rgb(t.muted))
                                                        .child(format!("0.1.{BUILD}")),
                                                ),
                                        ),
                                )
                                .child(self.update_rows(row(t, false), t, cx))
                                // 授權條件：App 裡也要列是用哪個工具做的
                                .child(row(t, false).child(label("單字歌的音樂", None, t)).child(
                                    ui::site(
                                        "song-by",
                                        nook_core::words::SONG_BY.0,
                                        nook_core::words::SONG_BY.1,
                                    ),
                                ))
                                .when(update::from_dmg(), |d| {
                                    d.child(row(t, false).child(
                                        "現在這支是從下載的安裝檔裡直接開的。把 Nook 拖進「應用程式」，之後從那裡開，換新版才換得到",
                                    ))
                                }),
                        ),
                    )
                    .child(group("外觀").child(self.look_rows(t, cx)))
                    .child(group("大小").child(self.size_rows(t, cx)))
                    .child(group("開啟和通知").child(self.start_rows(t, cx)))
                    .child(group("Natasha").child(self.natasha_rows(t, cx)))
                    .children(self.links_group(t, cx))
                    .child(group("下載的書").child(card(t).child(self.book_rows(t, cx))))
                    .child(
                        group("快速鍵").child(card(t).py(px(10.)).children(
                            keys().into_iter().map(|(k, what)| {
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(16.))
                                    .px(px(16.))
                                    .h(px(32.))
                                    .child(div().min_w_0().truncate().child(what))
                                    .child(div().flex().flex_none().gap(px(4.)).children(
                                        // 幾個按鍵用全形空白隔開，一個一塊
                                        k.split('　').map(|k| {
                                            div()
                                                .px(px(8.))
                                                .py(px(2.))
                                                .rounded(px(6.))
                                                .bg(rgb(t.hover))
                                                .text_size(tx(12.))
                                                .text_color(rgb(t.muted))
                                                .child(k.to_owned())
                                        }),
                                    ))
                            }),
                        )),
                    )
                    .child(group("帳號").child(card(t).child(self.account_rows(
                        row(t, true),
                        t,
                        cx,
                    )))),
            )
            .into_any_element()
    }

    /// 深淺色、深色和淺色各用哪個主題
    fn look_rows(&self, t: &Tokens, cx: &mut Context<Self>) -> gpui_kit::Div {
        let l = theme::look();
        let themes = |dark: bool, cx: &mut Context<Self>| {
            let picked = if dark { &l.dark } else { &l.light };
            div().flex().flex_wrap().gap(px(8.)).mx(px(-4.)).children(
                themes()
                    .iter()
                    .filter(|x| x.t.dark == dark)
                    .map(|x| theme_card(x, x.key == picked, t, cx)),
            )
        };
        card(t)
            .child(
                row(t, true)
                    .child(label("深淺色", Some("系統：跟著這台電腦現在的設定"), t))
                    .child(segments(
                        "look-mode",
                        [
                            ("系統", Mode::System),
                            ("淺色", Mode::Light),
                            ("深色", Mode::Dark),
                        ],
                        l.mode,
                        |l, v| l.mode = v,
                        t,
                        cx,
                    )),
            )
            .child(
                row(t, false)
                    .flex_col()
                    .items_start()
                    .gap(px(8.))
                    .child(label("深色主題", None, t))
                    .child(themes(true, cx)),
            )
            .child(
                row(t, false)
                    .flex_col()
                    .items_start()
                    .gap(px(8.))
                    .child(label("淺色主題", None, t))
                    .child(themes(false, cx)),
            )
    }

    fn start_rows(&self, t: &Tokens, cx: &mut Context<Self>) -> gpui_kit::Div {
        let l = theme::look();
        card(t)
            .child(
                row(t, true)
                    .child(label("打開 Nook 時", None, t))
                    .child(segments(
                        "start",
                        [("到館藏", false), ("回上次的地方", true)],
                        l.reopen,
                        |l, v| l.reopen = v,
                        t,
                        cx,
                    )),
            )
            .child(
                row(t, false)
                    .child(label(
                        "熱門的通知",
                        Some("報告寫好了、Reddit 被擋、主題沒搜成時跳出來"),
                        t,
                    ))
                    .child(segments(
                        "notify",
                        [("開", true), ("關", false)],
                        l.notify,
                        |l, v| l.notify = v,
                        t,
                        cx,
                    )),
            )
    }

    fn natasha_rows(&self, t: &Tokens, cx: &mut Context<Self>) -> gpui_kit::Div {
        let l = theme::look();
        card(t)
            .child(
                row(t, true)
                    .child(label("把回覆念出來", None, t))
                    .child(segments(
                        "voice",
                        [("開", true), ("關", false)],
                        l.voice,
                        |l, v| l.voice = v,
                        t,
                        cx,
                    )),
            )
            .child(
                row(t, false)
                    .child(label("人物", Some("一般比較省電；不畫就只放名字的圓"), t))
                    .child(segments(
                        "figure",
                        [
                            ("細緻", Figure::Fine),
                            ("一般", Figure::Plain),
                            ("不畫", Figure::Off),
                        ],
                        l.figure,
                        |l, v| l.figure = v,
                        t,
                        cx,
                    )),
            )
    }

    /// 佔多少、清掉（按兩次才真的清）
    fn book_rows(&self, t: &Tokens, cx: &mut Context<Self>) -> gpui_kit::Div {
        let s = &self.settings;
        let (n, size) = s.books;
        let text = if n == 0 {
            "這台還沒有下載過的書".into()
        } else {
            format!("{n} 本，{}", mb(size))
        };
        let buttons = if s.clearing {
            div()
                .flex()
                .gap(px(8.))
                .child(
                    Button::new("books-keep")
                        .ghost()
                        .small()
                        .label("不要")
                        .on_click(cx.listener(|r, _, _, cx| {
                            r.settings.clearing = false;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("books-clear-yes")
                        .danger()
                        .small()
                        .label("確定清掉")
                        .on_click(cx.listener(|r, _, _, cx| r.clear_books(cx))),
                )
        } else {
            div().child(
                Button::new("books-clear")
                    .small()
                    .label("清掉")
                    .disabled(n == 0)
                    .on_click(cx.listener(|r, _, _, cx| {
                        r.settings.clearing = true;
                        cx.notify();
                    })),
            )
        };
        row(t, true)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(text)
                    .child(div().text_size(tx(12.)).text_color(rgb(t.muted)).child(
                        "書庫、劃線、看到哪都在網站上，不會不見；要看時再下載。正在看的那本會留著",
                    ))
                    .children(
                        s.books_note
                            .clone()
                            .map(|n| div().text_color(rgb(t.warn)).child(n)),
                    ),
            )
            .child(buttons)
    }

    fn size_rows(&self, t: &Tokens, cx: &mut Context<Self>) -> gpui_kit::Div {
        let l = theme::look();
        let step = |id: &'static str, icon: IconName, tip: String, by: i32, off: bool| {
            Button::new(id)
                .ghost()
                .small()
                .icon(icon)
                .tooltip(tip)
                .disabled(off)
                .on_click(cx.listener(move |r, _, w, cx| r.set_look(|l| l.zoom_by(by), w, cx)))
        };
        let out = step(
            "zoom-out",
            IconName::Minus,
            format!("縮小（{MOD}-）"),
            -1,
            l.zoom <= ZOOM_MIN,
        );
        let into = step(
            "zoom-in",
            IconName::Plus,
            format!("放大（{MOD}+）"),
            1,
            l.zoom >= ZOOM_MAX,
        );
        card(t)
            .child(
                row(t, true)
                    .child(label("字大小", Some("整個 App 的字一起變"), t))
                    .child(segments(
                        "look-text",
                        [
                            ("小", TextSize::Small),
                            ("中", TextSize::Medium),
                            ("大", TextSize::Large),
                        ],
                        l.text,
                        |l, v| l.text = v,
                        t,
                        cx,
                    )),
            )
            .child(
                row(t, false)
                    .child(label("縮放", Some("整個畫面：字、圖、書頁一起放大"), t))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                well(t)
                                    .child(out)
                                    .child(
                                        div()
                                            .w(px(52.))
                                            .text_center()
                                            .child(format!("{}%", l.zoom)),
                                    )
                                    .child(into),
                            )
                            .child(
                                Button::new("zoom-reset")
                                    .small()
                                    .label("還原")
                                    .disabled(l.zoom == 100)
                                    .on_click(cx.listener(|r, _, w, cx| {
                                        r.set_look(|l| l.zoom = 100, w, cx)
                                    })),
                            ),
                    ),
            )
    }

    fn update_rows(&self, d: gpui_kit::Div, t: &Tokens, cx: &mut Context<Self>) -> gpui_kit::Div {
        let s = &self.settings;
        let size = s.up.as_ref().and_then(|v| v.size).filter(|n| *n > 0);
        if let Some(got) = &s.got {
            let n = got.load(Ordering::Relaxed);
            return d.child(match size {
                Some(all) => format!("下載中 {}%（{}）", (n * 100 / all).min(99), mb(all)),
                None => format!("下載中 {}", mb(n)),
            });
        }
        if PLATFORM.is_none() {
            return d.child("Windows 版還沒有安裝檔");
        }
        if s.ready {
            return d
                .child("新版換好了，重開就是")
                .child(restart_button("update-restart", self.chat_ended));
        }
        if self.api.is_none() {
            return d.child("登入後才查得到新版");
        }
        let Some(v) = &s.up else {
            let slow = s.note.as_deref() == Some(CHECKING) && self.waits.late("update");
            let note = if slow {
                Some("查新版比平常久，還在等…".into())
            } else {
                s.note.clone()
            };
            return d.children(note).child(
                Button::new("update-check")
                    .small()
                    .label("再查一次")
                    .on_click(cx.listener(|r, _, _, cx| r.check_update(cx))),
            );
        };
        let size = size.map(|n| format!("（{}）", mb(n))).unwrap_or_default();
        // 這版改了什麼：先看 3 行，按了展開
        let changes: Vec<&str> = (v.changes.as_deref().unwrap_or("").trim().lines()).collect();
        let hidden = changes.len().saturating_sub(CHANGES);
        let shown = if s.more { changes.len() } else { CHANGES };
        d.items_start()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .min_w_0()
                    .gap(px(4.))
                    .child(format!("有新版 {}{size}", v.version))
                    .children(changes.iter().take(shown).map(|l| {
                        div()
                            .text_size(tx(13.))
                            .text_color(rgb(t.muted))
                            .child(l.to_string())
                    }))
                    .when(hidden > 0, |d| {
                        d.child(
                            Button::new("update-more")
                                .ghost()
                                .xsmall()
                                .ml(px(-4.))
                                .icon(if s.more {
                                    IconName::ChevronUp
                                } else {
                                    IconName::ChevronDown
                                })
                                .label(if s.more {
                                    "收起".to_owned()
                                } else {
                                    format!("還有 {hidden} 行")
                                })
                                .on_click(cx.listener(|r, _, _, cx| {
                                    r.settings.more = !r.settings.more;
                                    cx.notify();
                                })),
                        )
                    })
                    // 下載失敗的原因；按「下載」再試
                    .children(
                        s.note
                            .clone()
                            .map(|n| div().text_color(rgb(t.warn)).child(n)),
                    ),
            )
            .child(
                Button::new("update-get")
                    .primary()
                    .small()
                    .label("下載")
                    .on_click(cx.listener(|r, _, _, cx| r.download_update(cx))),
            )
    }

    fn account_rows(&self, d: gpui_kit::Div, t: &Tokens, cx: &mut Context<Self>) -> gpui_kit::Div {
        if self.api.is_none() {
            let note = match &self.shelf {
                Shelf::NoLogin(n) => n.clone(),
                _ => None,
            };
            return d
                .child(
                    label("還沒登入", Some("用 QuarkTech 帳號登入，看你的書庫"), t).children(
                        note.map(|n| div().text_size(tx(12.)).text_color(rgb(t.muted)).child(n)),
                    ),
                )
                .child(
                    Button::new("sign-in")
                        .primary()
                        .small()
                        .label(self.sign_label("登入 QuarkTech"))
                        .on_click(cx.listener(|r, _, _, cx| r.sign_in(cx))),
                );
        }
        d.child("已連結 QuarkTech")
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        Button::new("relink")
                            .small()
                            .label(self.sign_label("重新連結"))
                            .disabled(self.signing_in && self.sign_page.is_none())
                            .tooltip("換一把新的金鑰（權限有變、或要換帳號時用）")
                            .on_click(cx.listener(|r, _, _, cx| r.sign_in(cx))),
                    )
                    .child(
                        Button::new("sign-out")
                            .ghost()
                            .small()
                            .label("登出")
                            // 連結中不給登出：背景清金鑰會跟剛存好的新金鑰撞在一起
                            .disabled(self.signing_in)
                            .tooltip("撤掉這台的金鑰、清掉下載的書")
                            .on_click(cx.listener(|r, _, _, cx| r.sign_out(cx))),
                    ),
            )
            .children(self.words_held().map(|h| {
                (div().text_color(rgb(t.muted)))
                    .child(format!("單字庫{h}，現在登出、重新連結會一起清掉"))
            }))
            .children(
                self.settings
                    .link
                    .clone()
                    .map(|n| div().text_color(rgb(t.muted)).child(n)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;

    fn rel(version: &str, sha256: &str) -> AppRelease {
        AppRelease {
            version: version.into(),
            size: None,
            sha256: sha256.into(),
            changes: None,
        }
    }

    #[test]
    fn newer_by_commit_count() {
        assert!(newer(&rel("0.1.181", ""), "180"));
        assert!(!newer(&rel("0.1.180", ""), "180"));
        assert!(!newer(&rel("0.1.99", ""), "180"));
        assert!(VERSION.starts_with(&format!("0.1.{BUILD}+")));
    }

    /// 對的留下正式檔名、不留 .part；對不上的兩個都不留
    #[test]
    fn download_keeps_only_verified_file() {
        let l = nook_core::ink_sync::test_listener();
        let base = format!("http://{}", l.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            for body in ["abc", "abd"] {
                let (mut s, _) = l.accept().unwrap();
                // 整個請求讀完才回：沒讀完就關，對方有時會先看到斷線
                let mut head = std::io::BufReader::new(&s).lines();
                while head.next().is_some_and(|l| !l.unwrap().is_empty()) {}
                write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\n{body}"
                )
                .unwrap();
            }
        });
        let dir = std::env::temp_dir().join(format!("nook-dl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let api = Client::new(&base, Some(nook_core::api::Token("t".into()))).unwrap();
        // "abc" 的 sha256
        let sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let n = Arc::new(AtomicU64::new(0));
        let p = download(&api, APP_MAC, &rel("0.1.2", sha), &dir, n.clone()).unwrap();
        assert_eq!(p, dir.join("Nook-0.1.2.dmg"));
        assert_eq!(std::fs::read(&p).unwrap(), b"abc");
        assert_eq!(n.load(Ordering::Relaxed), 3);
        download(&api, APP_MAC, &rel("0.1.3", sha), &dir, n).unwrap_err();
        h.join().unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
