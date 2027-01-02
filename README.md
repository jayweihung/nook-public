# Nook

jay 的書庫、影音、Wiki、熱門和 Natasha 的 App。桌面（Mac、Windows）和 Android 共用 Rust 核心。設計稿：`1214-2358-Nook設計稿v5.html`（任務 #311）。

| 資料夾 | 誰管 |
|---|---|
| `crates/nook-core` | nook-app：連線、登入、快取、同步、Natasha 對話 |
| `crates/nook-draw` | nook-chart：人物、關係圖、統計圖 |
| `crates/nook-jni`、`android/` | nook-app：Android（Kotlin 原生 View，資料一律走 nook-core） |
| `trend/` | nook-app：在 Mac 定時抓熱門和影片、送後端（`docs/trend.md`） |

## 支援的平台

- Mac、Windows 桌面版，Android（以 Galaxy Z Fold8 為主）。
- **不支援 Linux 桌面版**。CI 的 Linux 機器只跑 `nook-core`、`nook-draw` 的測試和編 Android；Mac、Windows 桌面版在各自的機器編。

資料和計算在 home 後端，打網頁現在用的同一批 API；App 只畫。

## 用到的音樂

單字歌的音樂是用 [ACE Music](https://acemusic.ai) 做的，AI 唱的。

## 打包 Mac 版

全綠後 CI 在 Mac Studio 跑 `scripts/mac-dmg.sh <sha> <commit 數> <資料夾>`，編好 Nook.app、包成 `Nook-0.1.<commit 數>.dmg`，放進網站的 `nook-mac/`。手動包也用它：要在沒有未 commit 檔案的工作樹跑，子模組 `vendor/common`（跟 qt-app 共用的登入、圖表） 要先拿好。

只做 ad-hoc 簽章（沒有 Developer ID、沒公證）。`assets/macos/Info.plist` 的 `NSMicrophoneUsageDescription` 不能少：沒有它，按住說話時系統不給麥克風。

## 在 Windows 自己編

給只能自己編、只走 https 的電腦（公司）。App 只連 `https://www.quarktech.org`，登入是開瀏覽器按同意，不用 VPN。

### 版本

公司只編這張表裡「自己編過」「用過」都有日期的最新一列：切到那個版本的 tag（`v<版本>`，例如 `v0.1.549`），照它裡面的說明做。還沒有這樣的列，就先不裝。表一律看 [GitHub 上公開版 main 的 README](https://github.com/jayweihung/nook-public#readme)：切到舊版以後，自己電腦裡這份是舊的。

| 版本（tag `v<版本>`） | commit | 自己編過 | 用過 |
|---|---|---|---|
| 0.1.1473 | `68e4a4c` | 2027-01-02 | 還沒 |
| 0.1.1455 | `77e66d9` | 2027-01-01 | 還沒 |
| 0.1.1367 | `7688bb3` | 2026-12-31 | 還沒 |
| 0.1.1222 | `5a00159` | 2026-12-30 | 還沒 |
| 0.1.1214 | `b1740a4` | 2026-12-28 | 還沒 |
| 0.1.1100 | `6073085` | 2026-12-27 | 還沒 |
| 0.1.1007 | `29063d5` | 2026-12-26 | 還沒 |
| 0.1.901 | `b64562d` | 2026-12-25 | 還沒 |
| 0.1.776 | `04c724e` | 2026-12-24 | 還沒 |
| 0.1.693 | `6593b84` | 2026-12-23 | 還沒 |
| 0.1.597 | `6a0ae35` | 2026-12-22 | 還沒 |
| 0.1.575 | `724618b` | 2026-12-22 | 還沒 |
| 0.1.568 | `2928a4d` | 2026-12-22 | 還沒 |
| 0.1.549 | `ec2ddee` | 2026-12-21 | 還沒 |

公開版從 0.1.549 起才有 tag；更早的版本（0.1.547、0.1.539、0.1.535 也照這份說明編過）只在私人 repo，公開版切不到。

「自己編過」是在乾淨的 Windows 只照這份說明、從原始碼編出來；「用過」是有人在有桌面的 Windows 開起來登入、每頁實際用一輪。

Windows 實測從零編譯 0.1.1455 花了 16 分 21 秒，從 0.1.1367 更新再編花了 5 分 16 秒。

### 要先裝

1. [Git](https://git-scm.com)。
2. [rustup](https://rustup.rs)（預設的 `x86_64-pc-windows-msvc`；第一次編會照 `rust-toolchain.toml` 自動下載那一版）。
3. Visual Studio Build Tools，勾「使用 C++ 的桌面開發」，要含 Windows SDK（release 版用裡面的 `fxc.exe` 編著色器）。沒有管理員權限就請 IT 裝。
4. WebView2 Runtime（Windows 11 內建，閱讀器和影音要用）。

裝完開新的 PowerShell，才看得到新的 PATH。

會從這些網站下載，被擋就把清單給 IT：`github.com`、`codeload.github.com`（原始碼）、`win.rustup.rs`、`static.rust-lang.org`（Rust）、`index.crates.io`、`static.crates.io`（套件）。App 用的時候連 `www.quarktech.org`，影片另外要 `www.youtube-nocookie.com`。

給網管看的：閱讀器和影片用 Windows 的 WebView2，它自己會連 `edge.microsoft.com` 查元件更新，不是 Nook 送的，擋掉也不影響使用。

### 公司的文件和原始碼

- 在 Nook 的館藏加「這台電腦的資料夾」、Wiki 切到「這台電腦」：檔案、檔名、整理出來的 Wiki 都留在這台，不送到 quarktech.org。
- 整理和回答的是這台 Herdr 裡的 Claude，它讀到的內容會送到 Claude 的服務；先確認公司准用。
- 不要在別台的 Herdr 用 `hc machine add` 加這台：加了那台就看得到這裡的對話，Nook 查不出來。

### 拿原始碼

從公開的 [`jayweihung/nook-public`](https://github.com/jayweihung/nook-public) 拿，不用登入 GitHub。它是 CI 測過的版本匯出來的：每一版一個 commit、一個 tag `v<版本>`，共用元件 common 已經放在 `vendor/common` 裡（不是子模組）。

放在短一點的路徑，不要放 OneDrive 裡：

```powershell
git config --global core.longpaths true          # 路徑可以超過 260 字
git config --global http.sslBackend schannel     # 公司會換 https 憑證時，git 用 Windows 的憑證庫
New-Item -ItemType Directory -Force "$env:USERPROFILE\src" | Out-Null
Set-Location "$env:USERPROFILE\src"
git clone https://github.com/jayweihung/nook-public.git nook
Set-Location nook
git checkout v<表裡的版本>
```

前兩行改的是你這個 Windows 帳號所有 git 的設定，不只 Nook；要改回來：`git config --global --unset core.longpaths`、`git config --global --unset http.sslBackend`。

### 編、開

```powershell
cargo build --release --locked -p nook-desktop
.\target\release\nook.exe
```

第一次要幾十分鐘、幾 GB；之後更新只編改到的。

編對了沒：資料夾裡 `VERSION` 檔寫 `0.1.<號碼>+<commit>`，兩段都跟表上那列一樣；Nook 設定頁的版本號是前半段 `0.1.<號碼>`（0.1.597 以前的，設定頁也有加號後面那段）。那是 CI 測過的原始 commit，公開版 `git log` 看到的 commit 是匯出時另做的，兩個不一樣是對的。

第一次開會停在登入頁：按「用 QuarkTech 帳號登入」，瀏覽器打開 quarktech.org，登入後按同意，回到 Nook 就進去了。5 分鐘內要按完，過了再按一次。金鑰存在 Windows 認證管理員（`org.quarktech.nook.apikey`），網站的金鑰清單上叫「nook・Windows」，可以在那裡停用。

### 更新

看 [GitHub 上公開版 main 的版本表](https://github.com/jayweihung/nook-public#readme)有沒有新的一列（不是自己電腦裡這份），有就：

```powershell
Set-Location "$env:USERPROFILE\src\nook"
git fetch --tags
git checkout v<表裡的版本>
cargo build --release --locked -p nook-desktop
```

先關掉開著的 Nook，不然 Windows 不讓換 `nook.exe`。

之前是從別的地方拿原始碼（不是 `nook-public`）的資料夾不能這樣更新：照上面「拿原始碼」另 clone 一份到新資料夾，舊的確定不用了再刪。

### 出問題時

| 看到 | 怎麼辦 |
|---|---|
| `git checkout` 說找不到 `v0.1.…` | 表上那版還沒匯出到公開版，或打錯版號；`git tag` 看有哪些 |
| `link.exe` not found | Build Tools 沒勾「使用 C++ 的桌面開發」，或沒開新的 PowerShell |
| 找不到 `fxc.exe` | 沒裝 Windows SDK；裝了還是找不到，把它的完整路徑放進 `GPUI_FXC_PATH` |
| 下載連不上 | 公司走代理時先設 `$env:HTTPS_PROXY='http://代理:埠'`，cargo、rustup、git 都認 |
| cargo 說 `CRYPT_E_NO_REVOCATION_CHECK` | 公司網路連不到憑證撤銷清單，先請 IT 放行；急著編，只在那個 PowerShell 視窗設 `$env:CARGO_HTTP_CHECK_REVOKE='false'`（先不查憑證有沒有被撤銷），編完就把視窗關掉 |
| 瀏覽器按了同意，Nook 沒反應 | 本機的 47914 埠被別的程式佔住，或防火牆擋了本機連線 |
| 瀏覽器開得了 quarktech.org，Nook 說連不上 | 先設上面的 `HTTPS_PROXY` 再從同一個 PowerShell 開 Nook（它不看 Windows 的系統代理設定）。還是不行，在瀏覽器點網址列的鎖頭看憑證是誰發的：寫公司名字，就是公司換了憑證，Nook 現在不認，先回報 |
| 閱讀器、影片是空的 | 裝 WebView2 Runtime |
| 影片說連不上 | 公司擋 YouTube；字幕、重點照看 |

### 公司版沒有的

- 設定頁的「下載新版」：照上面的「更新」自己編。
- 內嵌網頁截圖：`NOOK_SHOT` 存的圖裡，影片和閱讀器那塊是空的。

其他功能跟 Mac 版一樣；晶片頁要用站長的帳號登入才看得到。

### 存一張畫面

要一張畫面的圖（例如附在試裝紀錄）：設 `NOOK_SHOT` 再開，畫好存成 PNG 就自己關；沒人登入桌面、只有 SSH 也行。`NOOK_OPEN` 挑頁：`library`、`media`、`wiki`、`hot`、`classroom`、`chip`、`natasha`、`settings`；`NOOK_SHOT_WAIT` 是等幾秒再存（預設 10）。存好結束碼 0，失敗 1（原因在下面的 `nook-shot.log`）；存到的資料夾要先有。影片、閱讀器是內嵌網頁，圖裡那塊會空著。

```powershell
$env:NOOK_OPEN='wiki'; $env:NOOK_SHOT="$env:TEMP\nook-wiki.png"
$p = Start-Process -Wait -PassThru -RedirectStandardError "$env:TEMP\nook-shot.log" .\target\release\nook.exe
$p.ExitCode; Get-Content -Encoding UTF8 "$env:TEMP\nook-shot.log"
Remove-Item Env:NOOK_SHOT, Env:NOOK_OPEN
```

## 編 Android

在 Apple 晶片的 Mac 編，只編 arm64（真機和這種 Mac 的模擬器都是）：`cd android && ./gradlew assembleDebug`。`build-rust.sh` 先編 `libnook_jni.so`，閱讀器共用 `web/` 的 reader.html、reader.js。
