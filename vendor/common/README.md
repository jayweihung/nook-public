# common

qt-app 和 Nook 共用的程式（#764）。新的共用程式也放這裡；只有一個 App 用的不放。

| 資料夾 | 內容 | 誰管 |
|---|---|---|
| `crates/auth`（common-auth） | 登入拿金鑰（PKCE）、金鑰放系統保管；`android/` 是 Android 的 KeyVault | nook-app |
| `crates/chart`（common-chart） | K 線、統計圖的算圖層，輸出 `Prim`；`tests/fixtures` 是答案檔 | qt-chart |
| `crates/chart-gpui`（common-chart-gpui） | `Prim` 畫到 GPUI | qt-chart |
| `crates/pad`（common-pad） | 手寫板（#1300）：筆劃、橡皮擦、退一筆、她圈和寫的、匯出給模型看的圖、LaTeX 排版（`tex`）；送出那一刻帶哪塊板、她寫回來放哪（`carry`）；手機電腦寫同一塊要送什麼、收到怎麼合（`link`，連線由 App 做）；不連網、不寫檔、不寫 log | nook-chart（`carry`、`link`：nook-app） |
| `crates/pad-gpui`（common-pad-gpui） | 手寫板畫到 GPUI：滑鼠和筆、工具列（筆、橡皮擦、退一筆、清掉、這句帶不帶、收起）、捲動 | nook-app |
| `crates/pad-jni`（common-pad-jni） | Android 的手寫板：每個對話一塊板、送出那一刻凍結的那幾份，給 `android/pad` 的 JNI；App 的 JNI 依賴它，登出要叫 `forget` | nook-app |
| `android/pad` | 手寫板的 Android View：手指和筆、工具列、捲動；跟 `crates/pad-jni` 一起用 | nook-app |
| `crates/chat`（common-chat） | 跟 Natasha 的對話：一輪怎麼跑、邊寫邊出字；不連網、沒有金鑰 | qt-app |
| `crates/voice`（common-voice） | 跟 Natasha 用聲音聊：切句念稿、聽他講完了沒、開口就停、多久沒講話要暫停或結束（`stay`）、要不要自己開始聽（`open_mic`）、麥克風有沒有聲音（`silent`）；不連網、沒有金鑰 | qt-app |
| `crates/voice-cpal`（common-voice-cpal） | 電腦版的念稿播放；麥克風（說話鍵、一直聊、她在念時減掉她的聲音 `echo`、別的 App 在不在用）要開 `mic`；連後端由 App 給函式 | qt-app |
| `android/voice` | Android 的念稿播放、說話鍵、一直聊；連後端、切句由 App 給函式 | qt-app |
| `crates/avatar`（common-avatar） | 人物（Natasha、老師）：讀 VRM、動作和表情、離屏畫、模型檔的快取；不連網、沒有金鑰 | nook-chart |
| `crates/avatar-gpui`（common-avatar-gpui） | 人物貼到 GPUI 右下角 | nook-chart |
| `android/avatar` | 人物貼到 Android 的 View | nook-chart |
| `android/draw` | `Prim`（wire 的 byte）畫到 Android Canvas | qt-chart |

`Prim` 加一種時，`chart/src/render`（mod、svg、wire）、`chart-gpui`、`android/draw` 要在同一個 commit 改。

## 加功能之前

1. 對話、聲音、人物、圖表、登入這幾塊，動手前先在卡上問另一個 App 的格要不要用。兩邊會用的寫在這裡，不寫在自己的 App；一塊只有一個人寫。
2. 不能弄壞另一個 App：要換介面，先加新的，兩個 App 都換過去之後才刪舊的。
3. 每個 App 釘自己的 commit，改這裡不會馬上影響對方；對方更新子模組時才會拿到。

## 引用

App 用子模組 `vendor/common`（網址寫相對的 `../common.git`，換到哪個 git 主機都拉得到），Cargo 用路徑依賴；程式裡的舊名字用 `package` 留著：

```toml
qt-chart = { path = "../../vendor/common/crates/chart", package = "common-chart" }
```

## 改這裡

1. 在 App 的 `vendor/common` 裡改，跟 App 一起測。
2. 先推 common 的 `ci`（`git push ci HEAD:main`）：CI 的 Linux 機器跑排版、測試、clippy（管線 common，只測 main，結果在 CI/CD 頁）。
3. 綠了，App 那邊把子模組指到這個 commit，再推 App 的 ci。

`chart-gpui`、`avatar-gpui`、`pad-gpui`（GPUI）和 `android/*` 在這裡的 CI 不編，由 qt-app、Nook 的 CI 編到。

## 來源

2026-12-20 從 qt-app `8a6747f0` 的 `crates/qt-auth`、`crates/qt-chart`、`crates/qt-chart-gpui`、`android/draw` 搬來，之前的歷史在 qt-app。產生答案檔的 `tools/lwc-oracle`、`tools/plotly-oracle` 還在 qt-app。
