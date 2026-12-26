//! 設定頁記的（#544 外觀：深淺色、主題色票、字大小、縮放；#556 開啟時到哪頁、通知、Natasha）。電腦版和 Android 共用；
//! 只存這台，登出不刪（不是帳號的東西）。
//! 十一種主題的底色、字色、六色跟 Herdr 的設定頁一樣；「Nook」兩種是原本的暖棕。

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

/// 畫面用的顏色（0xRRGGBB）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Tokens {
    pub dark: bool,
    /// 內容底色
    pub bg: u32,
    /// 側欄、標題列、右欄
    pub panel: u32,
    /// 浮在內容上的卡片
    pub card: u32,
    /// 滑過、選到
    pub hover: u32,
    pub sel: u32,
    pub fg: u32,
    pub muted: u32,
    pub line: u32,
    pub accent: u32,
    /// 主色底上的字
    pub on_accent: u32,
    pub ok: u32,
    pub warn: u32,
    pub series1: u32,
    pub series2: u32,
    pub series3: u32,
    pub series4: u32,
    pub series5: u32,
    pub series6: u32,
}

/// 後端的圖（svg）照黑板的粉筆色畫好了：淺色主題時墊在圖底下的那塊深色
pub const CHALKBOARD: u32 = 0x12202b;

/// 上課那塊板子的底和字（同網頁，跟著外觀走）：深色是黑板配粉筆色，淺色是白板、字照主題
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Board {
    pub bg: u32,
    pub ink: u32,
    /// 小標
    pub tag: u32,
    /// 要點前的點、答案、答對
    pub good: u32,
    pub wrong: u32,
    /// 位置、字幕、沒選的
    pub faint: u32,
    /// 分隔線
    pub rule: u32,
    /// 滑過選項
    pub hover: u32,
}

impl Tokens {
    pub fn board(&self) -> Board {
        if self.dark {
            Board {
                bg: CHALKBOARD,
                ink: 0xf2f7ff,
                tag: 0xffe066,
                good: 0x7dff9b,
                wrong: 0xff8a8a,
                faint: 0x8fa3b8,
                rule: 0x2a3a47,
                hover: 0x1c3040,
            }
        } else {
            Board {
                bg: self.card,
                ink: self.fg,
                tag: self.accent,
                good: self.ok,
                wrong: 0xb3261e,
                faint: self.muted,
                rule: self.line,
                hover: self.hover,
            }
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Theme {
    pub key: &'static str,
    pub name: &'static str,
    pub t: Tokens,
}

/// a 混進 k（0～1）的 b
pub fn mix(a: u32, b: u32, k: f32) -> u32 {
    [16, 8, 0].iter().fold(0, |out, s| {
        let (x, y) = ((a >> s & 0xff) as f32, (b >> s & 0xff) as f32);
        out | ((x + (y - x) * k).round() as u32) << s
    })
}

fn luminance(c: u32) -> f32 {
    let ch = |s: u32| {
        let v = (c >> s & 0xff) as f32 / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0)
}

/// WCAG 對比
fn contrast(a: u32, b: u32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// 當小字用看得清楚（4.5）：不夠就往 `to` 靠；連 `to` 都不夠就用 `to`
pub(crate) fn readable(c: u32, to: u32, on: &[u32]) -> u32 {
    (0..=20)
        .map(|i| mix(c, to, i as f32 / 20.))
        .find(|c| on.iter().all(|b| contrast(*c, *b) >= 4.5))
        .unwrap_or(to)
}

/// Herdr 的一組色票：底、字、紅綠黃藍紫青
fn derive(bg: u32, fg: u32, [red, green, yellow, blue, magenta, cyan]: [u32; 6]) -> Tokens {
    let dark = luminance(bg) < 0.2;
    // 深色：側欄比內容暗、卡片比內容亮；淺色：側欄和卡片都比內容深一點點
    let (panel, card, hover, sel, line) = if dark {
        (
            mix(bg, 0, 0.2),
            mix(bg, 0xffffff, 0.045),
            mix(bg, 0xffffff, 0.055),
            mix(bg, 0xffffff, 0.1),
            mix(bg, 0xffffff, 0.1),
        )
    } else {
        (
            mix(bg, 0, 0.03),
            mix(bg, 0xffffff, 0.6),
            mix(bg, 0, 0.045),
            mix(bg, 0, 0.08),
            mix(bg, 0, 0.1),
        )
    };
    let on = [bg, panel, card];
    let accent = readable(blue, fg, &on);
    Tokens {
        dark,
        bg,
        panel,
        card,
        hover,
        sel,
        fg,
        muted: readable(mix(fg, bg, 0.35), fg, &on),
        line,
        accent,
        on_accent: if contrast(0xffffff, accent) >= contrast(0x15151a, accent) {
            0xffffff
        } else {
            0x15151a
        },
        ok: readable(green, fg, &on),
        warn: readable(yellow, fg, &on),
        series1: blue,
        series2: magenta,
        series3: green,
        series4: yellow,
        series5: red,
        series6: cyan,
    }
}

/// 全部主題，設定頁照這個順序排（深色、淺色各自的第一個是預設）
pub fn themes() -> &'static [Theme] {
    static T: OnceLock<Vec<Theme>> = OnceLock::new();
    T.get_or_init(|| {
        let d = |key, name, bg, fg, c| Theme {
            key,
            name,
            t: derive(bg, fg, c),
        };
        #[rustfmt::skip]
        let v = vec![
            Theme { key: "nook-dark", name: "Nook", t: Tokens {
                dark: true, bg: 0x1b1a18, panel: 0x151412, card: 0x242320, hover: 0x282622, sel: 0x34312b,
                fg: 0xece8e0, muted: 0xa39d91, line: 0x33302b, accent: 0xd9a066, on_accent: 0x1b1a18,
                ok: 0x7fbf8c, warn: 0xe0a85a,
                series1: 0xd29a5c, series2: 0x7fa8c8, series3: 0x7fbf8c, series4: 0xe0a85a, series5: 0xd0857a, series6: 0x8fb3b0,
            } },
            d("graphite", "Graphite", 0x17191d, 0xd2d4d9, [0xdc8c95, 0xa6bd91, 0xd8be87, 0x96b2d7, 0xb5a2ce, 0x8cbdc3]),
            d("ink", "Ink", 0x111720, 0xcdd6e4, [0xe58c9a, 0x89c5aa, 0xd9be82, 0x91b6ee, 0xb9a0e2, 0x85c4d0]),
            d("moss", "Moss", 0x151c19, 0xcdd7ce, [0xdf978d, 0xa0c4a2, 0xd4bc8b, 0x99b9cd, 0xbba4c8, 0x8bbdb5]),
            d("atom-one-dark", "Atom One Dark", 0x21252b, 0xabb2bf, [0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2]),
            d("catppuccin-mocha", "Catppuccin Mocha", 0x1e1e2e, 0xcdd6f4, [0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5]),
            d("everforest-dark", "Everforest Dark", 0x2d353b, 0xd3c6aa, [0xe67e80, 0xa7c080, 0xdbbc7f, 0x7fbbb3, 0xd699b6, 0x83c092]),
            d("rose-pine", "Rose Pine", 0x191724, 0xe0def4, [0xeb6f92, 0x31748f, 0xf6c177, 0x9ccfd8, 0xc4a7e7, 0xebbcba]),
            Theme { key: "nook-light", name: "Nook", t: Tokens {
                dark: false, bg: 0xfbfaf7, panel: 0xf4f1ea, card: 0xffffff, hover: 0xefebe2, sel: 0xe7e1d5,
                fg: 0x24221e, muted: 0x6f6a60, line: 0xe4dfd4, accent: 0x8a5a2b, on_accent: 0xffffff,
                ok: 0x3d7a4a, warn: 0x8f5a14,
                series1: 0x8a5a2b, series2: 0x3d6b8a, series3: 0x3d7a4a, series4: 0xa1661b, series5: 0x9a4a3e, series6: 0x4f6b6b,
            } },
            d("paper", "Paper", 0xffffff, 0x25272c, [0xc62a2a, 0x1a7f37, 0x8f5d00, 0x1f62d0, 0x7a45c8, 0x0f6f74]),
            d("catppuccin-latte", "Catppuccin Latte", 0xeff1f5, 0x4c4f69, [0xd20f39, 0x3d9929, 0xbb7718, 0x1e66f5, 0xc463aa, 0x179299]),
            d("everforest-light", "Everforest Light", 0xfdf6e3, 0x5c6a72, [0xf85552, 0x7e9000, 0xb27f00, 0x3a94c5, 0xd162ae, 0x309972]),
            d("rose-pine-dawn", "Rose Pine Dawn", 0xfaf4ed, 0x575279, [0xb4637a, 0x286983, 0xb67a28, 0x56949f, 0x907aa9, 0xc17471]),
        ];
        v
    })
}

/// 閱讀器頁選「跟 App」時的顏色：`window.nook.look({...})`
pub fn reader_js(t: &Tokens) -> String {
    let c = |v: u32| format!("#{v:06x}");
    let o = serde_json::json!({
        "dark": t.dark, "bg": c(t.bg), "panel": c(t.panel), "fg": c(t.fg), "muted": c(t.muted),
        "line": c(t.line), "accent": c(t.accent), "bad": c(t.series5),
    });
    format!("window.nook&&window.nook.look&&window.nook.look({o})")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl TextSize {
    /// 跟 Herdr 手機版一樣的倍數
    pub fn scale(self) -> f32 {
        match self {
            TextSize::Small => 0.9,
            TextSize::Medium => 1.,
            TextSize::Large => 1.15,
        }
    }
}

pub const ZOOM_MIN: u32 = 70;
pub const ZOOM_MAX: u32 = 200;

/// Natasha 的人物怎麼畫
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Figure {
    /// 整頁看時畫大張
    #[default]
    Fine,
    /// 一律畫小張（省電）
    Plain,
    /// 不畫，只放立繪（圓裡一個 N）
    Off,
}

/// 這台的設定
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub mode: Mode,
    /// 深色、淺色各選的主題（[`Theme::key`]）
    pub dark: String,
    pub light: String,
    pub text: TextSize,
    /// 整個畫面放大幾 %
    pub zoom: u32,
    /// 打開 App 回到上次關掉時的地方（關掉是到書庫）。以前叫 `reopen`、預設關：換了名字，舊檔裡沒人選過的「關」就不算
    #[serde(rename = "resume")]
    pub reopen: bool,
    /// 上次在哪頁；字是各 App 自己的，不認得就到書庫
    pub last: String,
    /// 熱門的系統通知（報告寫好、Reddit 被擋、主題沒搜成）
    pub notify: bool,
    /// Natasha 把回覆念出來
    pub voice: bool,
    pub figure: Figure,
    /// 拖過的欄寬（電腦版的分隔線；名字見 nook-desktop 的 split.rs），沒拖過的用預設
    pub widths: BTreeMap<String, u32>,
    /// 收起來的左欄（電腦版；名字同 widths）
    pub folded: BTreeSet<String>,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            mode: Mode::System,
            dark: "nook-dark".into(),
            light: "nook-light".into(),
            text: TextSize::Medium,
            zoom: 100,
            reopen: true,
            last: String::new(),
            notify: true,
            voice: true,
            figure: Figure::Fine,
            widths: BTreeMap::new(),
            folded: BTreeSet::new(),
        }
    }
}

impl Look {
    /// 收起一欄，收著的打開
    pub fn fold(&mut self, key: &str) {
        if !self.folded.remove(key) {
            self.folded.insert(key.to_owned());
        }
    }

    /// 沒有檔、壞掉、值不認得都用預設
    pub fn load(p: &Path) -> Self {
        let mut l: Look = std::fs::read(p)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        l.zoom = l.zoom.clamp(ZOOM_MIN, ZOOM_MAX);
        l
    }

    /// 先寫暫存檔再改名
    pub fn save(&self, p: &Path) -> std::io::Result<()> {
        let tmp = p.with_extension("json.part");
        std::fs::write(&tmp, serde_json::to_vec(self)?)?;
        std::fs::rename(&tmp, p)
    }

    /// 現在該用哪個主題（`system_dark`：系統現在是不是深色）
    pub fn theme(&self, system_dark: bool) -> &'static Theme {
        let dark = match self.mode {
            Mode::System => system_dark,
            Mode::Light => false,
            Mode::Dark => true,
        };
        let key = if dark { &self.dark } else { &self.light };
        let of = || themes().iter().filter(move |x| x.t.dark == dark);
        of().find(|x| x.key == key)
            .or_else(|| of().next())
            .expect("深淺色都有主題")
    }

    /// 選一個主題：深色的記在深色那格、淺色的記在淺色那格
    pub fn pick(&mut self, key: &str) {
        if let Some(x) = themes().iter().find(|x| x.key == key) {
            *(if x.t.dark {
                &mut self.dark
            } else {
                &mut self.light
            }) = key.into();
        }
    }

    /// 放大、縮小一格（10%）
    pub fn zoom_by(&mut self, step: i32) {
        self.zoom = self
            .zoom
            .saturating_add_signed(step * 10)
            .clamp(ZOOM_MIN, ZOOM_MAX);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_is_readable() {
        for x in themes() {
            let t = &x.t;
            for on in [t.bg, t.panel, t.card] {
                for (what, c) in [
                    ("fg", t.fg),
                    ("muted", t.muted),
                    ("accent", t.accent),
                    ("ok", t.ok),
                    ("warn", t.warn),
                ] {
                    let k = contrast(c, on);
                    assert!(
                        k >= 4.4,
                        "{} 的 {what} {c:06x} 在 {on:06x} 上只有 {k:.2}",
                        x.key
                    );
                }
            }
            assert!(contrast(t.on_accent, t.accent) >= 4.4, "{} 按鈕字", x.key);
            let b = t.board();
            for c in [b.ink, b.tag, b.good, b.wrong, b.faint] {
                assert!(contrast(c, b.bg) >= 4.4, "{} 黑板 {c:06x}", x.key);
            }
            assert_eq!(x.t.dark, luminance(t.bg) < 0.2, "{}", x.key);
        }
    }

    #[test]
    fn picks_and_falls_back() {
        let mut l = Look::default();
        assert_eq!(l.theme(true).key, "nook-dark");
        assert_eq!(l.theme(false).key, "nook-light");
        l.pick("rose-pine");
        l.pick("paper");
        l.pick("沒有這個");
        assert_eq!(
            (l.theme(true).key, l.theme(false).key),
            ("rose-pine", "paper")
        );
        l.mode = Mode::Dark;
        assert_eq!(l.theme(false).key, "rose-pine");
        // 淺色的主題寫進深色那格：不會在深色畫出白底
        l.dark = "paper".into();
        assert_eq!(l.theme(true).key, "nook-dark");
    }

    #[test]
    fn saves_and_survives_bad_files() {
        let p = std::env::temp_dir().join(format!("nook-look-{}.json", std::process::id()));
        let mut l = Look::default();
        l.zoom_by(2);
        l.fold("wiki");
        l.fold("sidebar");
        l.fold("sidebar");
        assert!(l.folded.contains("wiki") && l.folded.len() == 1);
        l.text = TextSize::Large;
        (l.reopen, l.notify, l.figure) = (false, false, Figure::Off);
        l.save(&p).unwrap();
        assert_eq!(Look::load(&p), l);
        for _ in 0..30 {
            l.zoom_by(1);
        }
        assert_eq!(l.zoom, ZOOM_MAX);
        std::fs::write(&p, r#"{"zoom":9000,"mode":"dark","reopen":false}"#).unwrap();
        let got = Look::load(&p);
        assert_eq!(
            (got.zoom, got.mode, got.text),
            (ZOOM_MAX, Mode::Dark, TextSize::Medium)
        );
        // 舊版存的檔沒有新的幾項：照預設（會通知、會念、畫人物、回到上次的地方；以前的 reopen 不算）
        assert!(got.notify && got.voice && got.reopen && got.figure == Figure::Fine);
        std::fs::write(&p, "壞掉").unwrap();
        assert_eq!(Look::load(&p), Look::default());
        let _ = std::fs::remove_file(&p);
    }
}
