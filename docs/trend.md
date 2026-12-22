# 熱門和影片的資料怎麼來

`trend/` 的程式在家裡的 Mac Studio 上定時抓各站的熱門和影片，送到網站後端；Nook（電腦、手機）只從後端讀。抓資料不叫模型，只有「深入查」會用 Claude。2026-12-17 從 Herdr 的 repo 搬過來（任務 #534），2026-12-23 從 MacBook Air 換到 Mac Studio（兩台不要同時跑）。

| 檔 | 做什麼 |
|---|---|
| `trend/fetch.js` | 抓 HN、Reddit、PTT、Dcard、Threads、Digg、last30days 和 YouTube 搜尋；也做「現在更新」「深入查」 |
| `trend/list.js` | 把抓到的整理成一份清單（分類、同一則新聞合併） |
| `trend/push.js` | 有變的才送到後端；問後端有沒有人按「現在更新」「深入查」 |
| `trend/install-mac.sh` | 裝或更新排程 |
| `trend/test.js` | 測試，不連網路：`node trend/test.js`（CI 由 `crates/nook-core/tests/trend.rs` 叫它） |

## 安裝、更新（Mac）

需要 node 24 以上（代理用得到）、Python 3.12 以上（安裝腳本自己找，路徑寫進排程；要指定就設 `PYTHON`）、Google Chrome（Reddit、Dcard、Threads 用它開頁），和 kit 收的 last30days：

```sh
trend/install-mac.sh ~/src/<kit 來源>/skills/last30days/scripts/last30days.py
```

改了 `trend/` 的程式，合進 main 後在 Mac 再跑一次才會換上：排程跑的是複製過去的那份。

| 排程 | 多久 | 做什麼 |
|---|---|---|
| `org.quarktech.nook.trend` | 10 分鐘 | 抓一輪、送後端；last30days 每 30 分鐘才跑 |
| `org.quarktech.nook.trend-run` | 20 秒 | 問後端有沒有人按「現在更新」「深入查」，順便拿你的主題、收藏、看過的影片 |

移除：`launchctl bootout gui/$(id -u)/<排程名>`，再刪 `~/Library/LaunchAgents/<排程名>.plist`。

Windows：資料夾是 `%LOCALAPPDATA%\Nook\trend`。目前沒有一台在跑；要用時在工作排程器建 `nook-trend`（10 分鐘，`node fetch.js <last30days.py>`）和 `nook-trend-run`（1 分鐘，`node fetch.js --run-poll`）。「深入查」只有 Mac 能做。

## 資料夾

`~/Library/Application Support/Nook/`：`trend-bin/` 是排程跑的程式，`trend/` 是資料。測試用 `NOOK_TREND_HOME` 換資料夾。

自己放的：

| 檔 | 內容 |
|---|---|
| `sync-origin` | 網站網址一行，要 `https://` |
| `push-key` | 寫入金鑰檔的路徑一行。金鑰檔自己放在別處，資料夾 700、檔案 600；不進 git、不進 plist。沒有就不送 |
| `proxy` | 可以沒有。`http://user:pass@host:port` 一行，權限 600。HN 的官方 API、自己的網站和用 Chrome 開的頁不走它 |
| `topics.txt`、`videos.txt`、`videos-skip.txt` | 備用的主題（一行一個，`#` 開頭是註解）。平常用後端的，一小時沒問到才讀這裡 |

程式寫的（主要的）：`feeds.json`、`topics.json`、`trends.json`、`videos.json`、`list.json`、`captions.json`、`status.json` 送後端；`pushed.json` 記送過什麼；`history.json` 記每則的分數變化；`run-seen.json` 記做到哪一次「現在更新」；`last.log` 是上一輪的輸出；`*-profile/` 是開頁用的瀏覽器設定檔，只有它們自己的 cookie，不讀你 Chrome 的登入。

## 現在更新、深入查

- 現在更新：後端 `GET /api/v1/trend/run` 回要做的事，只認 `topics`、`videos`、`all`，10 分鐘內按的才做，每次只做一遍。
- 深入查：不在這台做（#625）。Nook 按了送到後端 `POST /api/v1/trend/run?what=report`，後端照規矩收題（100 字、10 分鐘一題、同一題 24 小時一次、一天 20 題），叫醒 #nook 的情報查核員上網查、用 MCP 交報告；後端加 CSP 存起來，30 分鐘沒交就算失敗。

## 各站的規矩

- 全家共用一個對外 IP，抓得很保守；某站擋下來，就停 6、12、24 小時再試。
- Reddit 用代理也過不了 403，所以用 Chrome 開頁；last30days 自己的 Reddit 搜尋關掉。
- Digg 要裝 `digg-pp-cli`：`npx -y @mvanhorn/printing-press-library@0.1.27 install digg --cli-only`（要有 Go，裝在 `~/.local/bin`）。
- 不要給 X 的 cookie：2026-11-16 試過，帳號被停權。
