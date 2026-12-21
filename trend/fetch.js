// What's trending now (last30days --discover, global): no model is called, so no tokens. Run every 10 minutes as
// `node fetch.js <last30days.py>` by launchd (macOS) or Task Scheduler (Windows) (docs/trend.md); push.js
// sends what it writes to the trend folder below (`out`) to the site, where Nook reads it:
//   trends.json   last30days' discovery JSON (schema 1.x), replaced only by a run that succeeded
//   status.json   { started, finished, ok, error }: Nook's 「上次更新」; part { what, started, finished }:
//                 the last --topics / --videos (finished null: running; Nook's 更新中)
//   last.log      the last run's own output
//   videos.json   my videos: what YouTube's search found for each line of videos.txt (yours), kept, newest first, and
//                 searches to suggest (from what you played, and YouTube's search box; videos-skip.txt: no)
//   topics.json   my topics: what HN, PTT, Reddit and Dcard's searches found for each line of topics.txt (yours)
// <last30days.py>: the skill's scripts/last30days.py in your kit source.
// A proxy goes in <trend folder>/proxy, one line http://user:pass@host:port (keep it private: chmod 600 on macOS):
// last30days' requests and this script's own (the sites' searches and pages read without a browser) go through it,
// except HN's APIs and our own site (NO_PROXY, below);
// not the Chrome pages (Reddit, Dcard, Threads): a proxy didn't get past Reddit's 403, and Chrome's --proxy-server
// takes no password.
// PYTHON: the Python to run it with (default python3; on Windows python). CHROME: the Chrome or Edge for the pages
// read in a browser (Reddit, Dcard, Threads).
// 每 10 分鐘跑一次、全網熱門每 30 分鐘抓（不叫模型、不花 token）。代理寫在 trend/proxy 一行：last30days 和這支程式自己的請求走它。
const { spawn, spawnSync } = require("child_process");
const fs = require("fs");
const path = require("path");
const os = require("os");

// Nook's own folder; NOOK_TREND_HOME: another one (the tests)
// 資料放 Nook 自己的資料夾
const out = process.env.NOOK_TREND_HOME || path.join(process.platform === "darwin" ? path.join(os.homedir(), "Library", "Application Support", "Nook")
  : process.platform === "win32" ? path.join(process.env.LOCALAPPDATA || path.join(os.homedir(), "AppData", "Local"), "Nook")
  : path.join(process.env.XDG_DATA_HOME || path.join(os.homedir(), ".local", "share"), "nook"), "trend");
fs.mkdirSync(out, { recursive: true });
// a temp file per process: the scheduled run and one asked for may write the same file at once (Windows refuses a shared one)
const put = (name, text) => { const tmp = path.join(out, `${name}.${process.pid}.tmp`); fs.writeFileSync(tmp, text); fs.renameSync(tmp, path.join(out, name)); };
const now = () => new Date().toISOString().replace(/\.\d+Z$/, "Z");
const started = now();
// `node fetch.js --videos`: only the 影片 searches that are due (--run-poll runs it for 現在更新, so it shows
// at once); `--topics`: only 熱門's topic searches that are due (its ＋); `--player <id>`: prints what the player page
// needs for a video (playerExtra, below). No status.json, last30days or front pages.
// 只搜影片／只搜熱門主題／拿一支影片的預覽圖和字幕：面板按「＋」或播放時跑
// `--list`: only list.json again from the files there; `--push`: only send them to the site's backend (push.js);
// `--captions`: only the starred videos' subtitles (captions.json), then sent; `--run-poll`: asks the site whether
// 現在更新 was pressed elsewhere (Nook, the phone) and runs it (push.js poll; its own launchd job every 20 seconds,
// docs/trend.md「現在更新 from Nook」), and keeps the site's topics in topics-site.json
const RUN_POLL = process.argv[2] === "--run-poll";
const VIDEOS_ONLY = process.argv[2] === "--videos", TOPICS_ONLY = process.argv[2] === "--topics";
const LIST_ONLY = process.argv[2] === "--list", PUSH_ONLY = process.argv[2] === "--push", CAPTIONS_ONLY = process.argv[2] === "--captions";
const PLAYER = process.argv[2] === "--player" ? String(process.argv[3] ?? "") : null;
// status.json changed, the rest of it kept (a --topics run and the scheduled one may both be going)
const status = (patch) => { let s = {}; try { s = JSON.parse(fs.readFileSync(path.join(out, "status.json"), "utf8")) ?? {}; } catch {} put("status.json", JSON.stringify({ ...s, ...patch }) + "\n"); };
if (!VIDEOS_ONLY && !TOPICS_ONLY && !LIST_ONLY && !PUSH_ONLY && !CAPTIONS_ONLY && !RUN_POLL && PLAYER === null) status({ started, finished: null, ok: null, error: null });

// EXCLUDE_SOURCES=reddit: last30days' own Reddit search only gets 403 (Reddit's rows come from its page, below), and
// every try is one more hit from the house's IP / last30days 自己的 Reddit 搜尋只會 403，不讓它打
// jobs: its job-board guesses were 2.5 GB a month of proxy traffic and mostly found no board (measured 2026-11-26)
// polymarket: blocked in Taiwan (the ISP's block page), through the proxy's Taiwan exits too: 6.6 GB a month of failures
const env = { ...process.env, PYTHONDONTWRITEBYTECODE: "1", EXCLUDE_SOURCES: "reddit,jobs,polymarket" };   // no __pycache__ in the kit source (kit check: text files only)
let proxy = "";
try { proxy = fs.readFileSync(path.join(out, "proxy"), "utf8").split("\n")[0].trim().replace(/^[A-Z_]+=/, ""); } catch {}   // a NAME=url line too
if (proxy) {
  // Direct, not through the paid proxy: HN's official APIs (no IP blocks; last30days' comment trees were 2/3 of the
  // proxy's bytes, measured 2026-11-26) and our own site's backend (push.js). Stock and finance sources stay on it.
  let site = "";
  try { site = new URL(fs.readFileSync(path.join(out, "sync-origin"), "utf8").split("\n")[0].trim()).hostname; } catch {}
  const NO_PROXY = ["localhost", "127.0.0.1", "hn.algolia.com", "hacker-news.firebaseio.com", site].filter(Boolean).join(",");
  Object.assign(env, { HTTPS_PROXY: proxy, HTTP_PROXY: proxy, NO_PROXY });
  require("http").setGlobalProxyFromEnv({ HTTPS_PROXY: proxy, HTTP_PROXY: proxy, NO_PROXY });   // this script's fetch()
}

let error = null;
const l30 = process.argv[2];
if (VIDEOS_ONLY || TOPICS_ONLY || RUN_POLL || PLAYER !== null) {}
// last30days every 30 minutes, not every run (10): it is most of the proxy's bytes; last.log is written by every try
// 全網熱門每 30 分鐘才跑一次（每次都寫 last.log）：代理流量大多是它
else if (Date.now() - (fs.statSync(path.join(out, "last.log"), { throwIfNoEntry: false })?.mtimeMs ?? 0) < 29 * 60000) {}
else if (!l30 || !fs.existsSync(l30)) error = `找不到 last30days.py：排程給的路徑是「${l30 ?? ""}」（docs/trend.md「安裝」）`;
else {
  const tmp = path.join(out, "trends.json.tmp");
  // --no-browser-cookies: never read the browser's logins / 不讀瀏覽器的登入資料
  const python = process.env.PYTHON || (process.platform === "win32" ? "python" : "python3");
  const r = spawnSync(python, [l30, "--discover", "--emit=json", "--no-browser-cookies", "--output", tmp],
    { env, encoding: "utf8", maxBuffer: 64 << 20, timeout: 20 * 60000, windowsHide: true });
  fs.writeFileSync(path.join(out, "last.log"), `${r.stderr ?? ""}${r.error ? `\n${r.error.message}` : ""}`);
  try {
    if (r.status !== 0) throw new Error(r.error?.message || (r.stderr ?? "").trim().split("\n").pop() || `exit ${r.status}`);
    if (JSON.parse(fs.readFileSync(tmp, "utf8")).kind !== "discovery") throw new Error("輸出不是 discovery JSON");
    fs.renameSync(tmp, path.join(out, "trends.json"));
  } catch (e) {
    error = String(e.message ?? e).slice(0, 300) || "失敗";
    fs.rmSync(tmp, { force: true });
  }
}

// last30days names at most 10 topics (and enriches 6): list.js fills the list with each site's own front page,
// ranked by that site. feeds.json: { at, hn, reddit, ptt, dcard, threads, digg (arrays), errors: {...}, and for each
// site read gently (reddit, ptt, dcard, threads): <site>At, <site>BlockedAt, <site>Blocks }. Free, no keys, no model.
// 面板用各站自己的熱門（HN 首頁、Reddit r/all 今日、PTT 熱門看板、Dcard 熱門、Threads 推薦、Digg 排行）補足清單。

// Sites read gently, since a block is likely by IP and every device in the house shares it (a production crawler's
// advice): no login, its own Chrome version in the user agent, zh-TW first, once every 2 to 3 hours (a random pick,
// not on the hour); a sign of a block: no tries for 6 hours, then 12, then 24 (one try each time), and Nook says
// so. What a site gave last stays until a new try says otherwise.
// 全家共用 IP，所以保守：每站 2 到 3 小時一次；被擋停 6、12、24 小時，面板會說。
const HOUR_MS = 3600000;
// What the site keeps (topics-site.json, from --run-poll: what Nook keeps there, desktop and phone) while it is
// under an hour old: a list, or null (none, or too old: the files here are read instead)
// 後端的（一小時內抓的）：我的主題、播放紀錄、收藏影片；沒有才讀面板寫的檔
function fromSite(kind) {
  try {
    const f = path.join(out, "topics-site.json");
    if (Date.now() - fs.statSync(f).mtimeMs < HOUR_MS) { const l = JSON.parse(fs.readFileSync(f, "utf8"))?.[kind]; if (Array.isArray(l)) return l; }
  } catch {}
  return null;
}
// My topics: the site's, else the file here (one per line, # a comment)
function mine(kind, file) {
  // shortcut: at most 50 topics of 100 characters from the site (each one is a search on every site, from this home's one IP)
  const l = fromSite(kind);
  if (l) return l.slice(0, 50).map((x) => String(x).slice(0, 100));
  try { return fs.readFileSync(path.join(out, file), "utf8").split("\n").map((l) => l.trim()).filter((l) => l && !l.startsWith("#")); } catch { return []; }
}
async function gently(f, before, key, read, hours = 2) {
  const at = `${key}At`, blockedAt = `${key}BlockedAt`, blocks = `${key}Blocks`;
  for (const k of [key, at, blockedAt, blocks]) if (before?.[k] != null) f[k] = before[k];
  sharedBlock(f, key, "topics.json");
  const pause = 6 * HOUR_MS * 2 ** Math.min(2, Math.max(0, (f[blocks] ?? 1) - 1));
  if (Date.now() - Date.parse(f[blockedAt] ?? "") < pause) throw new Error(`被擋了，${Math.round(pause / HOUR_MS)} 小時內不再試（${f[blockedAt]}）`);
  if (Date.now() - Date.parse(f[at] ?? "") < (hours + Math.random()) * HOUR_MS) return;
  try {
    f[key] = await read();
  } catch (e) {
    if (e instanceof Blocked) Object.assign(f, { [blockedAt]: now(), [blocks]: (f[blocks] ?? 0) + 1 });
    throw e;
  }
  Object.assign(f, { [at]: now(), [blockedAt]: null, [blocks]: 0 });
}
// A block seen by the front pages (feeds.json) or by a topic search (topics.json) pauses that site for both: the
// other file's block, when it is the later one, comes into o (its <key>BlockedAt and <key>Blocks)
function sharedBlock(o, key, file) {
  let other = null;
  try { other = JSON.parse(fs.readFileSync(path.join(out, file), "utf8")); } catch {}
  const at = other?.[`${key}BlockedAt`];
  if (at && !(Date.parse(o[`${key}BlockedAt`] ?? "") >= Date.parse(at))) Object.assign(o, { [`${key}BlockedAt`]: at, [`${key}Blocks`]: other[`${key}Blocks`] ?? 1 });
}
// how long a site's block still pauses it (6, 12, 24 hours after it), in ms; 0: not paused
const pauseLeft = (o, key) => {
  const at = Date.parse(o[`${key}BlockedAt`] ?? "");
  return Number.isNaN(at) ? 0 : Math.max(0, at + 6 * HOUR_MS * 2 ** Math.min(2, Math.max(0, (o[`${key}Blocks`] ?? 1) - 1)) - Date.now());
};

// Reddit answers scripts (its .json, curl, Python, a "HeadlessChrome" browser) with 403 "blocked by network
// security", even through a residential proxy; the installed Chrome or Edge, headless but saying it is a plain Chrome,
// gets the page (tried 2026-11-16), with one profile of its own kept between runs (not a brand-new visitor each time).
// Reddit 擋腳本（連住宅代理也擋）；用本機的 Chrome／Edge 無頭開一頁（UA 不帶 Headless）就拿得到。
const REDDIT_URL = "https://www.reddit.com/r/all/top/?t=day";
const findChrome = () => [process.env.CHROME,
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
  ...["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"].flatMap((v) => process.env[v]
    ? [path.join(process.env[v], "Google", "Chrome", "Application", "chrome.exe"), path.join(process.env[v], "Microsoft", "Edge", "Application", "msedge.exe")] : []),
].find((p) => p && fs.existsSync(p));
// its major version, for a user agent like its own (Windows: the version folder beside the exe; chrome.exe --version prints nothing there)
function chromeMajor(exe) {
  try { const v = fs.readdirSync(path.dirname(exe)).find((n) => /^\d+\.\d+\./.test(n)); if (v) return v.split(".")[0]; } catch {}
  return /(\d+)\.\d+\./.exec(spawnSync(exe, ["--version"], { encoding: "utf8", timeout: 20000 }).stdout ?? "")?.[1] ?? "150";
}
// a text cut short: never in the middle of an emoji (half of one can't be written as UTF-8: a page was refused)
const cut = (s, n) => s.slice(0, n).replace(/[\ud800-\udbff]$/, "");
const unescapeHtml = (s) => s.replace(/&quot;/g, '"').replace(/&#39;|&#x27;/g, "'").replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&amp;/g, "&");
// the <shreddit-post> elements of the page (each says its title, subreddit, score, comments; a text post holds its
// words in slot="text-body"), NSFW ones left out
function redditPosts(html) {
  // \s: not <shreddit-post-overflow-menu> (an ad's menu)
  return [...html.matchAll(/<shreddit-post\s([^>]*)>([\s\S]*?)<\/shreddit-post>/g)]
    .map((m) => ({ ...Object.fromEntries([...m[1].matchAll(/([\w-]+)(?:="([^"]*)")?/g)].map((a) => [a[1], unescapeHtml(a[2] ?? "")])), inner: m[2] }))
    .filter((a) => a["post-title"] && a.permalink && !("nsfw" in a))
    .map((a) => {
      const discussion = new URL(a.permalink, "https://www.reddit.com").href;
      const text = a.inner.split(/slot="text-body"[^>]*>/)[1]?.split(/<[^>]+slot="|<\/shreddit-post/)[0] ?? "";
      return { title: a["post-title"], url: a["content-href"] || discussion, discussion, subreddit: a["subreddit-prefixed-name"] ?? "",
        score: Number(a.score) || 0, comments: Number(a["comment-count"]) || 0,
        created: Date.parse(a["created-timestamp"] ?? "") ? new Date(Date.parse(a["created-timestamp"])).toISOString() : undefined,
        body: cut(unescapeHtml(text.replace(/<\/p>|<br\s*\/?>/gi, "\n").replace(/<[^>]+>/g, "")).replace(/\n{3,}/g, "\n\n").trim(), 2000) };
    });
}
// a plain Chrome's user agent, its version the installed one's (150 when there's none); worked out once a run
let ua;
function chromeUa() {
  if (ua) return ua;
  const exe = findChrome(), v = exe ? chromeMajor(exe) : "150";
  return (ua = process.platform === "win32" ? `Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/${v}.0.0.0 Safari/537.36`
    : `Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/${v}.0.0.0 Safari/537.36`);
}
// a Reddit page as the installed Chrome renders it (--dump-dom), in its own profile, kept (nothing of yours is read);
// a page holds 3 posts and loads more as you scroll: a 2000 px tall window
function redditDom(url) {
  const exe = findChrome();
  if (!exe) throw new Error("沒有 Chrome 或 Edge（或設 CHROME）");
  const r = spawnSync(exe, ["--headless=new", `--user-data-dir=${path.join(out, "reddit-profile")}`, "--no-first-run", "--no-default-browser-check",
    `--user-agent=${chromeUa()}`, "--accept-lang=zh-TW,zh,en-US,en", "--window-size=1200,2000", "--disable-blink-features=AutomationControlled",
    "--virtual-time-budget=8000", "--dump-dom", url], { encoding: "utf8", maxBuffer: 64 << 20, timeout: 120000, windowsHide: true });
  const html = r.stdout ?? "";
  if (/blocked by network security/i.test(html)) throw new Blocked("被 Reddit 擋了（之後 6、12、24 小時再試一次）");
  return { html, error: r.error?.message };
}
async function readReddit() {
  const { html, error } = redditDom(REDDIT_URL), posts = redditPosts(html);
  if (!posts.length) throw new Error(error || `頁面裡沒有貼文（${html.length} 字）`);
  return posts;
}

// PTT: plain HTTP is enough (tried 2026-11-16); over18=1 is the site's own age check, not a sign-in. The most popular
// boards (hotboards.html, adult ones left out), and on each the site's own search recommend:50 (the newest 20 posts
// with 50 or more 推), most 推 first; 爆 counts as 100. 9 requests, 5 seconds apart.
// PTT：純 HTTP；熱門看板前 8 個（濾掉成人板），每板用站內搜尋「推文 ≥ 50」的最新 20 篇，依推文數排。
const PTT = "https://www.ptt.cc", PTT_BOARDS = 8;
// shortcut: adult boards by name, add one when it shows up in hotboards
const PTT_ADULT = /^(sex|AV|japanavgirls|Beauty|AdultPics|Hentai|PttSexy|feminine_sex|BB-Love)/i;
const PTT_BLOCK = /請確認您已滿|Just a moment|cf-chl|Attention Required|verify you are human/i;
// one PTT page, 5 seconds after the last one this run asked for
let pttLast = 0;
async function pttGet(p) {
  const wait = pttLast + 5000 - Date.now();
  if (wait > 0) await new Promise((ok) => setTimeout(ok, wait));
  pttLast = Date.now();
  const r = await fetch(PTT + p, { headers: { "user-agent": chromeUa(), "accept-language": "zh-TW,zh;q=0.9,en;q=0.8", cookie: "over18=1" }, signal: AbortSignal.timeout(30000) });
  const html = await r.text();
  if (r.status === 403 || r.status === 429 || PTT_BLOCK.test(html)) throw new Blocked(`被 PTT 擋了（HTTP ${r.status}；之後 6、12、24 小時再試一次）`);
  if (!r.ok) throw new Error(`HTTP ${r.status}`);
  return html;
}
// a board's list page (or its search's) as posts: title, link, 推 (爆 is 100, X1…XX below 0), when
function pttList(html, board) {
  const posts = [];
  for (const ent of html.split('<div class="r-ent">').slice(1)) {
    const a = /<a href="(\/bbs\/[^"]+\/M\.(\d+)\.[^"]+\.html)">([\s\S]*?)<\/a>/.exec(ent);
    if (!a) continue;   // deleted
    const s = /<div class="nrec">(?:<span[^>]*>([^<]*)<\/span>)?/.exec(ent)?.[1] ?? "";
    posts.push({ title: unescapeHtml(a[3]).trim(), url: PTT + a[1], board, author: /<div class="author">([^<]*)</.exec(ent)?.[1] ?? "",
      score: s === "爆" ? 100 : s.startsWith("X") ? -10 * (s[1] === "X" ? 10 : Number(s[1]) || 1) : Number(s) || 0, created: new Date(Number(a[2]) * 1000).toISOString() });
  }
  return posts;
}
async function readPtt() {
  const boards = [...(await pttGet("/bbs/hotboards.html")).matchAll(/<div class="board-name">([^<]+)<\/div>/g)].map((m) => m[1]).filter((b) => !PTT_ADULT.test(b)).slice(0, PTT_BOARDS);
  const posts = [];
  for (const board of boards) posts.push(...pttList(await pttGet(`/bbs/${board}/search?q=recommend%3A50`), board));
  if (!posts.length) throw new Error("熱門看板裡沒有文章");
  return posts.sort((x, y) => y.score - x.score || y.created.localeCompare(x.created));
}
// Each post's text, read once (trend/ptt-text.json keeps them), on every run (not only when the list is read again):
// the 20 best not read yet, so the list has them all in a few hours and then only new posts cost a request.
// 每篇內文只讀一次；每輪讀 20 篇還沒讀的（依推文數），幾個小時內讀完，之後只讀新文章。
async function pttTexts(f) {
  let texts = {};
  try { texts = JSON.parse(fs.readFileSync(path.join(out, "ptt-text.json"), "utf8")); } catch {}
  try {
    for (const p of (f.ptt ?? []).filter((x) => texts[x.url] == null).slice(0, 20)) {
      try { texts[p.url] = pttText(await pttGet(p.url.slice(PTT.length))); } catch (e) { if (e instanceof Blocked) throw e; texts[p.url] = ""; }
    }
  } finally {
    for (const p of f.ptt ?? []) if (texts[p.url]) p.body = texts[p.url];
    put("ptt-text.json", JSON.stringify(Object.fromEntries((f.ptt ?? []).filter((x) => texts[x.url] != null).map((x) => [x.url, texts[x.url]]))) + "\n");
  }
}
// a post's own words: what's between the header lines and 「※ 發信站」 (no signature, no 推文), 2000 characters at most
function pttText(html) {
  const main = /<div id="main-content"[^>]*>([\s\S]*)/.exec(html)?.[1] ?? "";
  return cut(unescapeHtml(main.replace(/<div class="article-metaline(-right)?">[\s\S]*?<\/div>/g, "").split(/※ 發信站|<span class="f2">※/)[0]
    .replace(/<br\s*\/?>/gi, "\n").replace(/<[^>]+>/g, "")).replace(/\n--\s*$/m, "").replace(/\n{3,}/g, "\n\n").trim(), 2000);
}

// A page opened by the installed Chrome or Edge, headless but saying it is a plain Chrome, driven over DevTools
// (127.0.0.1 only) for pages where --dump-dom never returns (they never go idle): keeps the bodies of the responses
// whose url matches `keep`, waits up to `wait` seconds (less once done(bodies) or the text matches `stop`), scrolls
// `scrolls` times (more of a feed), and gives { status (the page's own), text (what it shows), html, bodies }.
// One profile of its own per site, kept between runs (nothing of yours is read).
async function chromePage(site, url, { keep, wait = 30, done = () => false, stop = null, scrolls = 0 }) {
  const exe = findChrome();
  if (!exe) throw new Error("沒有 Chrome 或 Edge（或設 CHROME）");
  const profile = path.join(out, `${site}-profile`), sleep = (ms) => new Promise((ok) => setTimeout(ok, ms));
  fs.mkdirSync(profile, { recursive: true });
  fs.rmSync(path.join(profile, "DevToolsActivePort"), { force: true });
  const chrome = spawn(exe, ["--headless=new", `--user-data-dir=${profile}`, "--no-first-run", "--no-default-browser-check", `--user-agent=${chromeUa()}`,
    "--accept-lang=zh-TW,zh,en-US,en", "--window-size=1200,2000", "--disable-blink-features=AutomationControlled",
    "--remote-debugging-address=127.0.0.1", "--remote-debugging-port=0", "about:blank"], { stdio: "ignore", windowsHide: true });
  let ws;
  try {
    let port;
    for (let i = 0; i < 100 && !port; i++) { await sleep(100); try { port = fs.readFileSync(path.join(profile, "DevToolsActivePort"), "utf8").split("\n")[0]; } catch {} }
    if (!port) throw new Error("Chrome 沒開起來");
    const tab = (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()).find((t) => t.type === "page");
    ws = new WebSocket(tab.webSocketDebuggerUrl);
    await new Promise((ok, no) => { ws.onopen = ok; ws.onerror = () => no(new Error("連不上 Chrome")); });
    let id = 0, status = 0;
    const waiting = new Map(), resp = new Map(), bodies = [];
    const cdp = (method, params = {}) => new Promise((ok) => { waiting.set(++id, ok); ws.send(JSON.stringify({ id, method, params })); });
    ws.onmessage = async (e) => {
      const m = JSON.parse(e.data);
      if (m.id) { waiting.get(m.id)?.(m); waiting.delete(m.id); return; }
      if (m.method === "Network.responseReceived") {
        if (m.params.type === "Document" && !status) status = m.params.response.status;
        resp.set(m.params.requestId, m.params.response);
      }
      const r = m.method === "Network.loadingFinished" && resp.get(m.params.requestId);
      if (r && keep.test(r.url)) bodies.push({ url: r.url, status: r.status, body: (await cdp("Network.getResponseBody", { requestId: m.params.requestId })).result?.body ?? "" });
    };
    const read = async (expression) => (await cdp("Runtime.evaluate", { expression, returnByValue: true })).result?.result?.value ?? "";
    const shows = () => read("document.title + ' ' + (document.body?.innerText ?? '').slice(0, 3000)");
    await cdp("Network.enable");
    await cdp("Page.navigate", { url });
    let text = "";
    for (let i = 0; i < wait && !done(bodies); i++) {
      await sleep(1000);
      if (stop?.test(text = await shows())) break;
    }
    for (let i = 0; i < scrolls && !stop?.test(text); i++) {
      await read("window.scrollTo(0, document.body.scrollHeight)");
      await sleep(4000 + Math.random() * 2000);
    }
    return { status, text: await shows(), html: await read("document.documentElement.outerHTML"), bodies };
  } finally { ws?.close(); chrome.kill(); }
}

// Dcard: Cloudflare answers its API (and plain HTTP) with 403; opened in Chrome, https://www.dcard.tw/f asks Dcard's
// API itself (tried 2026-11-16): its popular list (globalPaging/page …listKey=popular…) is kept, about 21 posts.
// Every 3 to 4 hours. Dcard：Cloudflare 擋 API；本機 Chrome 無頭開熱門頁，接下頁面自己抓的熱門清單。3 到 4 小時一次。
// shortcut: adult forums by alias besides the post's own nsfw flag, add one when it shows up
const DCARD_ADULT = /^(sex|sexuality|bdsm|lgbt_sex|sex_toy|r18|adult|18x)$/i;
const CF_BLOCK = /Attention Required|you have been blocked|unable to access/i;
async function readDcard() {
  const p = await chromePage("dcard", "https://www.dcard.tw/f", { keep: /globalPaging\/page.*listKey=popular/, done: (b) => b.length > 0, stop: CF_BLOCK });
  const list = p.bodies[0];
  if (!list && (CF_BLOCK.test(p.text) || /Just a moment|verify you are human/i.test(p.text))) throw new Blocked("被 Dcard 擋了（之後 6、12、24 小時再試一次）");
  if (list?.status !== 200) throw new Error(`拿不到熱門清單（HTTP ${list?.status ?? p.status}）`);
  const posts = [], ids = new Set();
  const walk = (o) => {
    if (!o || typeof o !== "object") return;
    if (typeof o.title === "string" && o.forumAlias && Number.isInteger(o.id) && "likeCount" in o && !ids.has(o.id)) { ids.add(o.id); posts.push(o); }
    for (const v of Object.values(o)) walk(v);
  };
  walk(JSON.parse(list.body));
  const shown = posts.filter((x) => !x.nsfw && !x.unsafe && !DCARD_ADULT.test(x.forumAlias)).map((x) => ({ title: x.title,
    url: `https://www.dcard.tw/f/${x.forumAlias}/p/${x.id}`, score: x.likeCount ?? 0, comments: x.totalCommentCount ?? x.commentCount ?? 0,
    board: x.forumName ?? x.forumAlias, forum: x.forumAlias, created: x.createdAt, body: String(x.excerpt ?? "").trim() }));
  if (!shown.length) throw new Error("熱門清單裡沒有文章");
  return shown;
}

// Threads has no logged-out trending list (search is empty, the Trending Topics API is US and Japan, with Meta's app
// review); what it shows a visitor from here is its own pick of posts, about 10 a load (the page's JSON and the
// feed page one scroll brings). So each run's pick is added to the last day's, most 讚 first, 30 kept.
// Threads 沒有訪客看得到的熱門榜；開首頁拿它推薦給訪客的約 10 則，累積 24 小時、依讚數排，留 30 則。
async function readThreads(before) {
  const p = await chromePage("threads", "https://www.threads.com/", { keep: /\/graphql\//, wait: 8, scrolls: 2 });
  if (p.status && p.status !== 200 || /checkpoint|verify you are human|unusual activity|請稍後再試|Please wait a few minutes/i.test(p.text))
    throw new Blocked(`被 Threads 擋了（HTTP ${p.status}；之後 6、12、24 小時再試一次）`);
  const found = [];
  const walk = (o) => {
    if (Array.isArray(o)) o.forEach(walk);
    else if (o && typeof o === "object") { if (Array.isArray(o.thread_items) && o.thread_items[0]?.post?.code) found.push(o.thread_items[0].post); else Object.values(o).forEach(walk); }
  };
  for (const m of p.html.matchAll(/<script type="application\/json"[^>]*>([\s\S]*?)<\/script>/g)) if (m[1].includes("thread_items")) try { walk(JSON.parse(m[1])); } catch {}
  for (const b of p.bodies) for (const line of b.body.split("\n")) if (line.includes("thread_items")) try { walk(JSON.parse(line)); } catch {}
  const fresh = found.map((x) => { const text = (x.caption?.text ?? "").trim(); return { title: cut(text.replace(/\s+/g, " "), 120) || "(無文字)",
    url: `https://www.threads.com/@${x.user?.username}/post/${x.code}`, score: x.like_and_view_counts_disabled ? 0 : x.like_count ?? 0, body: cut(text, 2000),
    comments: x.text_post_app_info?.direct_reply_count ?? 0, author: x.user?.username ?? "", created: new Date(x.taken_at * 1000).toISOString(), seen: now() }; });
  if (!fresh.length) throw new Error("首頁沒有貼文（要登入了，或版面改了）");
  const all = new Map([...(before?.threads ?? []).filter((x) => Date.now() - Date.parse(x.seen ?? "") < 24 * HOUR_MS), ...fresh].map((x) => [x.url, x]));
  return [...all.values()].sort((a, b) => b.score - a.score).slice(0, 30);
}

// My videos: videos.txt holds one YouTube search per line (e.g. TWICE 子瑜; # starts a comment). Each is run on
// YouTube's own search page (uploads of this week) and read from its ytInitialData: no key, no browser (a search
// page needs no PO token; only playing or downloading does). Gently, from the home IP every device in the house
// shares (a production crawler's advice, 2026-11-16): a search at most once every 3 hours, a few seconds apart, zh-TW, the
// installed Chrome's version in the user agent, YouTube's cookies kept between runs (a visitor coming back, not a
// new one each time). A sign of a block (429, the consent or sorry page, "confirm you're not a bot", no
// ytInitialData) stops all searches for 6 hours, then 12, then 24 (one try each time, with fresh cookies); a page
// with ytInitialData but no videos is "nothing this week", not a block.
// shortcut: Node's TLS fingerprint, not Chrome's (curl_cffi isn't installed); if YouTube starts blocking, that or a YouTube Data API key (search.list, 100 a day free).
// shortcut: scrapes the search page, it breaks when YouTube changes it; the same API key then.
// 我的影片：videos.txt 一行一個搜尋；每個搜尋 3 小時最多一次；被擋就全部停 6、12、24 小時（全家共用一個 IP，寧可保守）。
// Each topic has three lists, each its own YouTube search, a video maybe in more than one (the 影片 tab's 看 bar):
//   rel    最相關: YouTube's own order, any upload time; once a day
//   views  最多人看: YouTube sorted by view count (sp=CAM); once a day
//   new    最新上傳: this week's uploads every 3 hours, gathered: one stays while it's under 5 weeks old (YouTube's
//          upload-date sort is gone, it answers by relevance; its month filter lets old ones through)
// 每個主題三份清單，各是一次 YouTube 搜尋：最相關、最多人看（每天一次）、最新上傳（每 3 小時搜這週的，累積 5 週）。
const LISTS = { rel: { sp: "", every: 24 * HOUR_MS }, views: { sp: "&sp=CAM%3D", every: 24 * HOUR_MS }, new: { sp: "&sp=EgIIAw%3D%3D", every: 3 * HOUR_MS } };
const VIDEO_KEEP = 600;
class Blocked extends Error {}
async function ytSearch(q, ua, cookies, sp) {
  const r = await fetch(`https://www.youtube.com/results?search_query=${encodeURIComponent(q)}${sp}&hl=zh-TW&gl=TW`, {
    headers: { "user-agent": ua, "accept-language": "zh-TW,zh;q=0.9", cookie: Object.entries(cookies).map(([k, v]) => `${k}=${v}`).join("; ") },
    signal: AbortSignal.timeout(30000) });
  for (const c of r.headers.getSetCookie()) { const m = /^([^=;\s]+)=([^;]*)/.exec(c); if (m) cookies[m[1]] = m[2]; }
  const html = await r.text();
  if (r.status === 429 || /consent\.youtube\.com|google\.com\/sorry/.test(r.url) || /confirm you.re not a bot/i.test(html)) throw new Blocked(`YouTube 擋了（HTTP ${r.status}）`);
  if (!r.ok) throw new Error(`HTTP ${r.status}`);
  const m = /var ytInitialData = (\{.*?\});<\/script>/s.exec(html);
  if (!m) throw new Blocked("頁面裡沒有搜尋結果的資料（可能被擋）");
  // the videos (videoRenderer) and the Shorts shelves' items (shortsLockupViewModel: no channel; "觀看次數：… · 6 小時前")
  const found = [], shorts = [];
  const walk = (o) => {
    if (!o || typeof o !== "object") return;
    if (o.videoRenderer) found.push(o.videoRenderer);
    else if (o.shortsLockupViewModel) shorts.push(o.shortsLockupViewModel);
    else for (const v of Object.values(o)) walk(v);
  };
  walk(JSON.parse(m[1]));
  return [...found.filter((v) => v.videoId).map((v) => ({ id: v.videoId, title: (v.title?.runs ?? []).map((x) => x.text).join(""),
    channel: (v.ownerText?.runs?.[0]?.text ?? "").trim(), length: v.lengthText?.simpleText ?? "",
    views: v.viewCountText?.simpleText ?? "", published: v.publishedTimeText?.simpleText ?? "" })),
  ...shorts.map((s) => {
    const [views = "", published = ""] = String(s.overlayMetadata?.secondaryText?.content ?? "").split(" · ");
    return { id: s.onTap?.innertubeCommand?.reelWatchEndpoint?.videoId, title: s.overlayMetadata?.primaryText?.content ?? "",
      channel: "", length: "Shorts", views, published };
  }).filter((x) => x.id)];
}
// A video is about a topic when its title has more than half the topic's words ("JISOO earthquake": both; "tzuyu
// run away": 2 of 3), since YouTube fills a thin week with whatever it likes (another member's vlog, a drama
// trailer). A word may list other names after "/" (TWICE 子瑜/tzuyu/쯔위): any of them counts; YouTube is
// searched with the first.
// 影片標題要有主題超過一半的字；一個字可用 / 寫別名（子瑜/tzuyu/쯔위），標題有其中一個就算，搜尋用第一個
const topicWords = (q) => q.toLowerCase().split(/\s+/).filter(Boolean).map((w) => w.split("/").filter(Boolean));
const searchText = (q) => q.split(/\s+/).filter(Boolean).map((w) => w.split("/")[0]).join(" ");
const about = (q, title) => {
  const ws = topicWords(q), t = String(title).toLowerCase();
  return ws.filter((alts) => alts.some((a) => t.includes(a))).length > ws.length / 2;
};
// YouTube's 「6 小時前」/「3 週前」/「2 年前」 as days (Infinity when it says nothing)
const daysAgo = (s) => {
  const m = /(\d+)\s*(秒|分鐘|分|小時|天|週|周|個月|月|年)/.exec(String(s ?? ""));
  return m ? Number(m[1]) * ({ 秒: 1 / 86400, 分鐘: 1 / 1440, 分: 1 / 1440, 小時: 1 / 24, 天: 1, 週: 7, 周: 7, 個月: 30, 月: 30, 年: 365 }[m[2]]) : Infinity;
};
async function videos() {
  let queries = [], before = null;
  queries = mine("video_topic", "videos.txt");
  try { before = JSON.parse(fs.readFileSync(path.join(out, "videos.json"), "utf8")); } catch {}
  // a search taken out of videos.txt takes its videos with it, and so does a video not about its search; one from
  // before the lists counts as 最相關 until that list is searched again
  const v = { queries, done: {}, errors: {}, blockedAt: before?.blockedAt ?? null, blocks: before?.blocks ?? 0, cookies: before?.cookies ?? {},
    items: (before?.items ?? []).filter((x) => queries.includes(x.query) && about(x.query, x.title)).map((x) => ({ ...x, lists: x.lists ?? { rel: 999 } })) };
  for (const q of queries) for (const l of Object.keys(LISTS)) if (before?.done?.[`${l} ${q}`]) v.done[`${l} ${q}`] = before.done[`${l} ${q}`];
  const left = () => (v.blockedAt ? Date.parse(v.blockedAt) + 6 * HOUR_MS * 2 ** Math.min(Math.max(v.blocks - 1, 0), 2) - Date.now() : 0);   // 6, 12, 24 hours
  const paused = left() > 0;
  if (v.blockedAt && !paused) v.cookies = {};   // the try after a block starts clean
  const ua = chromeUa();
  let asked = false;
  search: for (const q of paused ? [] : queries) for (const [l, { sp, every }] of Object.entries(LISTS)) {
    const k = `${l} ${q}`;
    if (Date.now() - Date.parse(v.done[k] ?? "") < every) continue;
    if (asked) await new Promise((ok) => setTimeout(ok, 3000 + Math.random() * 4000));
    asked = true;
    try {
      // 最新上傳 takes only what says it's from the last 5 weeks (the Shorts shelves, no date shown, ignore the filter)
      const got = (await ytSearch(searchText(q), ua, v.cookies, sp)).filter((x) => about(q, x.title) && (l !== "new" || daysAgo(x.published) <= 35)), at = now();
      // rel and views start over in YouTube's order (its rank kept); new gathers. A video under another topic stays
      // there, never two
      if (l !== "new") for (const x of v.items) if (x.query === q && x.lists?.[l] !== undefined) { x.lists = { ...x.lists }; delete x.lists[l]; }
      const byId = new Map(v.items.map((x) => [x.id, x])), fresh = [];
      got.forEach((x, i) => {
        const had = byId.get(x.id);
        if (!had) { const n = { ...x, query: q, found: at, lists: { [l]: i } }; fresh.push(n); byId.set(x.id, n); }
        else if (had.query === q) Object.assign(had, { views: x.views || had.views, published: x.published || had.published, lists: { ...had.lists, [l]: i } });
      });
      v.items = [...fresh, ...v.items];
      v.done[k] = at;
      Object.assign(v, { blockedAt: null, blocks: 0 });
    } catch (e) {
      v.errors[q] = String(e.message ?? e).slice(0, 200);
      if (e instanceof Blocked) { Object.assign(v, { blockedAt: now(), blocks: v.blocks + 1 }); break search; }
    }
  }
  // 最新上傳 lets go of a video once it's 5 weeks old (its 「…前」 from when it was found)
  for (const x of v.items) if (x.lists.new !== undefined && Date.now() - Date.parse(x.found) + daysAgo(x.published) * 864e5 > 35 * 864e5) {
    x.lists = { ...x.lists }; delete x.lists.new;
  }
  v.items = v.items.filter((x) => Object.keys(x.lists).length);   // in none of its topic's lists any more: gone
  if (left() > 0) v.errors[""] = `被 YouTube 擋了：${Math.ceil(left() / HOUR_MS)} 小時後再試一次`;
  v.items = v.items.slice(0, VIDEO_KEEP);
  await suggest(v, before, ua, paused);
  put("videos.json", JSON.stringify(v) + "\n");
}

// Searches you might want, shown in the 影片 tab as 建議 (＋ 加入 puts one in videos.txt, 不要 in videos-skip.txt), no
// tokens: from the videos you played (the site's history, else plays.json) a channel you watched 2 or more of, a
// word in 2 or more of their titles (Chinese, with no spaces between words: the longest run of 2 to 4 characters in 3
// or more); and what YouTube's own search box suggests for each of your searches, asked once a day each, a few
// seconds apart, not while YouTube's search is paused for a block.
// 建議的主題（不花 token）：看過 2 支以上的頻道、看過的標題裡反覆出現的詞、YouTube 搜尋框對每個主題的建議（每天一次）。
const SUGGEST_EVERY = 24 * HOUR_MS;
const NOISE = /^(the|and|for|with|from|official|video|music|live|full|ver|version|shorts|teaser|trailer|cover|reaction|eng|sub|subs|vlog|m\/v)$/i;
async function suggest(v, before, ua, paused) {
  let plays = [], skip = [];
  plays = fromSite("history");   // played in Nook or the phone, else (none there yet too) plays.json
  if (!plays?.length) try { plays = JSON.parse(fs.readFileSync(path.join(out, "plays.json"), "utf8")); } catch {}
  skip = mine("muted_topic", "videos-skip.txt").map((l) => l.toLowerCase());
  const found = new Map();
  const add = (q, why) => {
    const k = q.trim().toLowerCase();
    if (k && !found.has(k) && !skip.includes(k) && !v.queries.some((x) => x.toLowerCase().includes(k))) found.set(k, { q: q.trim(), why });
  };
  const watched = [...new Map((Array.isArray(plays) ? plays : []).map((p) => [p.id, p])).values()];
  const count = (keys) => { const m = new Map(); for (const p of watched) for (const k of new Set(keys(p))) m.set(k, (m.get(k) ?? 0) + 1); return m; };
  for (const [c, n] of count((p) => [p.channel].filter(Boolean))) if (n >= 2) add(c, `你看過這個頻道 ${n} 支影片`);
  const words = (t) => (String(t).match(/[A-Za-z][\w'’.-]{2,}|[\uAC00-\uD7A3]{2,}/g) ?? []).map((w) => w.toLowerCase()).filter((w) => !NOISE.test(w));
  for (const [w, n] of count((p) => words(p.title))) if (n >= 2) add(w, `你看過的 ${n} 支影片標題都有`);
  const grams = [...count((p) => (String(p.title).match(/[\u4E00-\u9FFF]+/g) ?? []).flatMap((s) => {
    const g = [];
    for (let k = 2; k <= 4; k++) for (let i = 0; i + k <= s.length; i++) g.push(s.slice(i, i + k));
    return g;
  }))].filter(([, n]) => n >= 3);
  for (const [g, n] of grams) if (!grams.some(([h, m]) => h !== g && h.includes(g) && m >= n)) add(g, `你看過的 ${n} 支影片標題都有`);
  v.suggested = {};
  let asked = false;
  for (const q of v.queries) {
    const last = before?.suggested?.[q];
    v.suggested[q] = last;
    if (!paused && !(Date.now() - Date.parse(last?.at ?? "") < SUGGEST_EVERY)) try {
      if (asked) await new Promise((ok) => setTimeout(ok, 3000 + Math.random() * 4000));
      asked = true;
      const r = await fetch(`https://suggestqueries.google.com/complete/search?client=firefox&ds=yt&hl=zh-TW&gl=TW&q=${encodeURIComponent(q)}`,
        { headers: { "user-agent": ua }, signal: AbortSignal.timeout(15000) });
      if (r.ok) v.suggested[q] = { at: now(), list: ((await r.json())[1] ?? []).slice(0, 10) };
    } catch {}   // kept the last list: tried again next run
    for (const s of (v.suggested[q]?.list ?? []).slice(0, 4)) add(s, `YouTube 對「${q}」的建議`);
  }
  v.suggest = [...found.values()].slice(0, 12);
}

// My topics (熱門's own, as 影片 has its): topics.txt holds one search per line (# starts a comment). Each is
// searched on four sites, each its own way (tried 2026-11-16):
//   hn      Algolia's search API, stories of the last 7 days
//   ptt     ALLPOST, the board every post is copied to, names the boards (its own rows cut the titles and have no 推);
//           the 3 boards with most hits are then searched themselves (pttGet: 5 s apart)
//   reddit  its search page, top of the week, in the installed Chrome (--dump-dom, as its front page)
//   dcard   its search page, newest first, in Chrome past Cloudflare: the page carries its results as JSON
// A site and topic about once an hour (jay's call); a result stays only if its title has at least half the topic's
// words, as in 影片. A block pauses the site for 6, 12, 24 hours, the front pages too (sharedBlock).
// 我的主題：topics.txt 一行一個；每小時左右搜 HN、PTT、Reddit、Dcard；被擋那站連熱門一起停 6、12、24 小時。
const TOPIC_SITES = ["hn", "ptt", "reddit", "dcard"], TOPIC_EVERY = 50 * 60000, TOPIC_KEEP = 15;
async function hnSearch(q) {
  const since = Math.floor(Date.now() / 1000) - 7 * 86400;
  const r = await fetch(`https://hn.algolia.com/api/v1/search?query=${encodeURIComponent(q)}&tags=story&hitsPerPage=30&numericFilters=created_at_i>${since}`,
    { signal: AbortSignal.timeout(30000) });
  if (r.status === 429) throw new Blocked("被 HN 擋了（HTTP 429）");
  if (!r.ok) throw new Error(`HTTP ${r.status}`);
  return ((await r.json()).hits ?? []).map((h) => ({ title: h.title, url: h.url || `https://news.ycombinator.com/item?id=${h.objectID}`,
    discussion: `https://news.ycombinator.com/item?id=${h.objectID}`, points: h.points ?? 0, comments: h.num_comments ?? 0, created: h.created_at }));
}
async function pttSearch(q) {
  const hits = new Map();
  for (const p of pttList(await pttGet(`/bbs/ALLPOST/search?q=${encodeURIComponent(q)}`), "ALLPOST")) {
    const b = /\/bbs\/([^/]+)\//.exec(p.url)?.[1];
    if (b && b !== "ALLPOST" && !PTT_ADULT.test(b)) hits.set(b, (hits.get(b) ?? 0) + 1);
  }
  const posts = [];
  for (const [b] of [...hits].sort((x, y) => y[1] - x[1]).slice(0, 3)) posts.push(...pttList(await pttGet(`/bbs/${b}/search?q=${encodeURIComponent(q)}`), b));
  return posts.sort((x, y) => y.score - x.score || y.created.localeCompare(x.created));
}
// Reddit's search page: each result is a post-title link, then its 票 and 則留言 (faceplate-number), its time
// (faceplate-timeago) a little before the link
function redditSearchPosts(html) {
  const parts = html.split('data-testid="post-title-text"');
  return parts.slice(1).map((p, i) => {
    const href = /href="([^"]+)"/.exec(p)?.[1] ?? "", nums = [...p.split("search-telemetry-tracker")[0].matchAll(/<faceplate-number number="(\d+)"/g)].map((m) => Number(m[1]));
    const ts = [...parts[i].matchAll(/<faceplate-timeago[^>]*ts="([^"]+)"/g)].pop()?.[1];
    const discussion = href ? new URL(href, "https://www.reddit.com").href : "";
    return { title: unescapeHtml(/>([\s\S]*?)<\/a>/.exec(p)?.[1]?.replace(/<[^>]+>/g, "") ?? "").replace(/\s+/g, " ").trim(), url: discussion, discussion,
      subreddit: /\/(r\/[^/]+)\//.exec(href)?.[1] ?? "", score: nums[0] ?? 0, comments: nums[1] ?? 0, created: ts ? new Date(ts).toISOString() : undefined,
      nsfw: /nsfw&quot;:true/.test(p.split("search-telemetry-tracker")[1] ?? "") };
  }).filter((x) => x.title && x.discussion && !x.nsfw);
}
async function redditSearch(q) {
  const { html, error } = redditDom(`https://www.reddit.com/search/?q=${encodeURIComponent(q)}&sort=top&t=week`);
  if (html.length < 20000) throw new Error(error || `搜尋頁是空的（${html.length} 字）`);   // a search with no results is still a full page
  return redditSearchPosts(html);
}
// Dcard's search page sends its results inside the page (Next's self.__next_f.push strings): each "searchPost"'s
// post, read as JSON from its opening brace
function objectAt(s, i) {
  let depth = 0, inStr = false;
  for (let j = i; j < s.length; j++) {
    const c = s[j];
    if (inStr) { if (c === "\\") j++; else if (c === '"') inStr = false; }
    else if (c === '"') inStr = true;
    else if (c === "{") depth++;
    else if (c === "}" && --depth === 0) { try { return JSON.parse(s.slice(i, j + 1)); } catch { return null; } }
  }
  return null;
}
async function dcardSearch(q) {
  const p = await chromePage("dcard", `https://www.dcard.tw/search?query=${encodeURIComponent(q)}&sort=created`, { keep: /^$/, wait: 8, stop: CF_BLOCK });
  const text = [...p.html.matchAll(/self\.__next_f\.push\(\[1,("(?:[^"\\]|\\.)*")\]\)/g)].map((m) => { try { return JSON.parse(m[1]); } catch { return ""; } }).join("");
  if (!text.includes('"searchPost"') && (CF_BLOCK.test(p.text) || /Just a moment|verify you are human/i.test(p.text))) throw new Blocked("被 Dcard 擋了（之後 6、12、24 小時再試一次）");
  const posts = [];
  for (const m of text.matchAll(/"searchPost":\{"post":/g)) { const o = objectAt(text, m.index + m[0].length); if (o?.id && o.title) posts.push(o); }
  return posts.filter((x) => !x.nsfw && !x.unsafe && !DCARD_ADULT.test(x.forumAlias ?? "")).map((x) => ({ title: String(x.title).replace(/<[^>]+>/g, ""),
    url: x.forumAlias ? `https://www.dcard.tw/f/${x.forumAlias}/p/${x.id}` : `https://www.dcard.tw/p/${x.id}`, score: x.likeCount ?? 0,
    comments: x.totalCommentCount ?? x.commentCount ?? 0, board: x.forumName ?? x.forumAlias ?? "", forum: x.forumAlias, created: x.createdAt,
    body: String(x.excerpt ?? "").replace(/<[^>]+>/g, "").trim() }));
}
const SEARCH = { hn: hnSearch, ptt: pttSearch, reddit: redditSearch, dcard: dcardSearch };
async function topics() {
  let queries = [], before = null, texts = {};
  queries = mine("hot_topic", "topics.txt");
  try { before = JSON.parse(fs.readFileSync(path.join(out, "topics.json"), "utf8")); } catch {}
  try { texts = JSON.parse(fs.readFileSync(path.join(out, "ptt-text.json"), "utf8")); } catch {}
  // a topic taken out of topics.txt goes with its results
  const t = { queries, at: now(), items: {}, done: {}, errors: {} };
  for (const s of TOPIC_SITES) for (const k of ["BlockedAt", "Blocks"]) if (before?.[s + k] != null) t[s + k] = before[s + k];
  for (const q of queries) {
    t.items[q] = {};
    for (const s of TOPIC_SITES) { t.items[q][s] = before?.items?.[q]?.[s] ?? []; if (before?.done?.[`${s} ${q}`]) t.done[`${s} ${q}`] = before.done[`${s} ${q}`]; }
  }
  let asked = false;
  for (const s of TOPIC_SITES) {
    sharedBlock(t, s, "feeds.json");
    if (pauseLeft(t, s) > 0) { t.errors[s] = `被擋了：${Math.ceil(pauseLeft(t, s) / HOUR_MS)} 小時後再試一次`; continue; }
    for (const q of queries) {
      const k = `${s} ${q}`;
      if (Date.now() - Date.parse(t.done[k] ?? "") < TOPIC_EVERY) continue;
      if (asked && s !== "ptt") await new Promise((ok) => setTimeout(ok, 3000 + Math.random() * 4000));   // pttGet keeps its own 5 s
      asked = true;
      try {
        // the last 30 days only (PTT's search gives a board's newest 20 matches, however old)
        const recent = (x) => !x.created || Date.now() - Date.parse(x.created) < 30 * 864e5;
        t.items[q][s] = (await SEARCH[s](q)).filter((x) => about(q, x.title) && recent(x)).slice(0, TOPIC_KEEP)
          .map((x) => (texts[x.url] && !x.body ? { ...x, body: texts[x.url] } : x));
        t.done[k] = now();
        Object.assign(t, { [`${s}BlockedAt`]: null, [`${s}Blocks`]: 0 });
      } catch (e) {
        t.errors[k] = String(e.message ?? e).slice(0, 200);
        if (e instanceof Blocked) { Object.assign(t, { [`${s}BlockedAt`]: now(), [`${s}Blocks`]: (t[`${s}Blocks`] ?? 0) + 1 }); break; }
      }
    }
  }
  t.since = track(Object.values(t.items).flatMap((o) => Object.values(o).flat()));
  put("topics.json", JSON.stringify(t) + "\n");
}

async function feeds() {
  const f = { at: now(), hn: [], reddit: [], ptt: [], dcard: [], threads: [], digg: [], errors: {} };
  let before = null;
  try { before = JSON.parse(fs.readFileSync(path.join(out, "feeds.json"), "utf8")); } catch {}
  try {
    const r = await fetch("https://hn.algolia.com/api/v1/search?tags=front_page&hitsPerPage=30", { signal: AbortSignal.timeout(30000) });
    if (!r.ok) throw new Error(`HTTP ${r.status}`);
    f.hn = ((await r.json()).hits ?? []).sort((a, b) => (b.points ?? 0) - (a.points ?? 0)).map((h) => ({
      title: h.title, url: h.url || `https://news.ycombinator.com/item?id=${h.objectID}`,
      discussion: `https://news.ycombinator.com/item?id=${h.objectID}`, points: h.points ?? 0, comments: h.num_comments ?? 0, created: h.created_at,
    }));
  } catch (e) { f.errors.hn = String(e.message ?? e).slice(0, 200); }
  for (const [key, read, hours] of [["reddit", readReddit], ["ptt", readPtt], ["dcard", readDcard, 3], ["threads", () => readThreads(before)]])
    try { await gently(f, before, key, read, hours); } catch (e) { f.errors[key] = String(e.message ?? e).slice(0, 200); }
  // PTT's texts every run, unless PTT is paused (a block) or its list failed: a block here pauses PTT as gently() does
  if (!f.errors.ptt) try { await pttTexts(f); } catch (e) {
    f.errors.ptt = String(e.message ?? e).slice(0, 200);
    if (e instanceof Blocked) Object.assign(f, { pttBlockedAt: now(), pttBlocks: (f.pttBlocks ?? 0) + 1 });
  }
  // digg-pp-cli on PATH (docs/trend.md): the stories of every Digg topic in the last 24 h, by Digg Score
  const d = spawnSync(process.platform === "win32" ? "digg-pp-cli.exe" : "digg-pp-cli", ["top", "--limit", "30", "--agent"],
    { encoding: "utf8", maxBuffer: 16 << 20, timeout: 120000, windowsHide: true });
  try {
    if (d.status !== 0) throw new Error(d.error?.message || (d.stderr ?? "").trim().split("\n").pop() || `exit ${d.status}`);
    f.digg = (JSON.parse(d.stdout).results ?? []).map((s) => ({
      title: s.title, url: s.url, description: s.description ?? "", score: s.diggScore ?? 0, sources: s.postCount ?? 0, topic: s.topic ?? "",
      created: s.publishedAt ? new Date(s.publishedAt).toISOString() : undefined,
    }));
  } catch (e) { f.errors.digg = String(e.message ?? e).slice(0, 200); }
  f.since = track(["hn", "reddit", "ptt", "dcard", "threads", "digg"].flatMap((s) => f[s] ?? []));
  put("feeds.json", JSON.stringify(f) + "\n");
}

// How each row moved: history.json keeps, per link, when it was first seen and its score at each
// run (the last 24; a link not seen for 2 days is dropped). Each row gets first (when it showed up) and rise (its
// score now against its oldest one 1 to 3 hours ago, when higher); gives when the history began (Nook calls
// nothing new in its first hours).
// 每則第一次出現的時間和每輪的分數（最近 24 次）：面板據此標「新進榜」「↑ 升溫」。
// shortcut: a --topics run beside the scheduled one may lose one run's samples (both rewrite history.json); a lock if it shows
function track(rows) {
  let h = {};
  try { h = JSON.parse(fs.readFileSync(path.join(out, "history.json"), "utf8")); } catch {}
  const t = Date.now(), at = now(), links = (h.links ??= {});
  h.since ??= at;
  for (const x of rows) {
    const score = x.score ?? x.points ?? 0, e = (links[x.url] ??= { first: at, samples: [] });
    e.last = at;
    e.samples = [...e.samples, [at, score]].slice(-24);
    const old = e.samples.find(([s]) => t - Date.parse(s) >= HOUR_MS && t - Date.parse(s) <= 3 * HOUR_MS);
    x.first = e.first;
    delete x.rise;   // a site's rows carried over from the last run bring last run's
    if (old && score > old[1]) x.rise = { by: score - old[1], from: old[1], hours: Math.max(1, Math.round((t - Date.parse(old[0])) / HOUR_MS)) };
  }
  for (const [u, e] of Object.entries(links)) if (t - Date.parse(e.last) > 48 * HOUR_MS) delete links[u];
  put("history.json", JSON.stringify(h) + "\n");
  return h.since;
}
// What the player page needs beyond the video, for one video: its storyboard spec (where YouTube keeps the small
// frames of its progress-bar preview, one every few seconds; the format: yt-dlp's _extract_storyboard), for the 背光
// to follow the video, and its subtitles, for the glass caption card: [[start ms, duration ms, text]…], Traditional
// Chinese first (a zh-TW / zh-Hant track; else a track YouTube translates to zh-Hant; else as it is). Asked as
// YouTube's Android app asks (youtubei player): the web page's subtitle links want a token a script can't make
// (tried 2026-11-16: empty or 429). Kept a day in player-extra.json; printed as JSON, or {} when there's nothing.
// 一支影片的預覽小圖位置（背光跟著劇情）和字幕（玻璃字卡）：用 YouTube Android app 的方式問一次，存一天。
const ANDROID = { clientName: "ANDROID", clientVersion: "20.10.38", androidSdkVersion: 34, hl: "zh-TW", gl: "TW" };
const ANDROID_UA = "com.google.android.youtube/20.10.38 (Linux; U; Android 14) gzip";
async function playerExtra(id) {
  if (!/^[\w-]{11}$/.test(id)) return void process.stdout.write("{}");
  let kept = {};
  try { kept = JSON.parse(fs.readFileSync(path.join(out, "player-extra.json"), "utf8")); } catch {}
  if (kept[id] && Date.now() - Date.parse(kept[id].at) < 24 * HOUR_MS) return void process.stdout.write(JSON.stringify(kept[id]));
  const extra = await askPlayer(id);
  const t = Date.now();
  kept = Object.fromEntries(Object.entries(kept).filter(([, v]) => t - Date.parse(v.at) < 24 * HOUR_MS));
  kept[id] = extra;
  put("player-extra.json", JSON.stringify(kept) + "\n");
  process.stdout.write(JSON.stringify(extra));
}
async function askPlayer(id) {
  const r = await fetch("https://www.youtube.com/youtubei/v1/player?prettyPrint=false", { method: "POST", signal: AbortSignal.timeout(15000),
    headers: { "content-type": "application/json", "user-agent": ANDROID_UA }, body: JSON.stringify({ context: { client: ANDROID }, videoId: id }) });
  const j = await r.json();
  // turned away (429, or "sign in to confirm you're not a bot"): an error, not "no subtitles"
  if (!r.ok || (j.playabilityStatus?.status && j.playabilityStatus.status !== "OK")) throw new Error(`YouTube ${r.status} ${j.playabilityStatus?.status ?? ""}`);
  const tracks = j.captions?.playerCaptionsTracklistRenderer?.captionTracks ?? [];
  const sub = async (t, tlang) => {
    const c = await fetch(`${t.baseUrl.replace(/&fmt=[^&]*/, "")}&fmt=json3${tlang ? `&tlang=${tlang}` : ""}`, { headers: { "user-agent": ANDROID_UA }, signal: AbortSignal.timeout(15000) });
    if (!c.ok) return null;
    const lines = ((await c.json().catch(() => null))?.events ?? []).map((e) => [e.tStartMs ?? 0, e.dDurationMs ?? 0, (e.segs ?? []).map((s) => s.utf8 ?? "").join("").replace(/\s+/g, " ").trim()]).filter((l) => l[2]);
    return lines.length ? lines : null;
  };
  const hant = tracks.find((t) => /^zh-(TW|Hant|HK)/i.test(t.languageCode)), any = tracks.find((t) => /^zh/i.test(t.languageCode)) ?? tracks.find((t) => t.languageCode === "en") ?? tracks[0];
  let cap = null;
  try { cap = hant ? await sub(hant) : any ? (await sub(any, "zh-Hant")) ?? (await sub(any)) : null; } catch {}
  return { at: now(), sb: j.storyboards?.playerStoryboardSpecRenderer?.spec ?? "", cap: cap ?? [], tracks: tracks.length };
}
// captions.json: the subtitles of the videos you starred (the site's fav_video, else stars.json), {id: [[start ms, duration ms, text]…]}, sent to
// the site (push.js) for the phone's 聽歌, which can't ask YouTube itself the way this does. A video's are asked once
// (a few new ones a run, apart, as YouTube counts the house's requests); one with none is asked again after a week.
// Under the site's 5 MB: the longest are left out.
// 收藏影片的字幕，送到網站給手機聽歌用；每次只抓幾支新的，沒字幕的一週後再試
async function captions() {
  let stars = {}, kept = {};
  const fav = fromSite("fav_video");   // starred in Nook or the phone, else (none there yet too) stars.json
  if (fav?.length) stars = Object.fromEntries(fav.map((x) => [x.id, x]));
  else try { stars = JSON.parse(fs.readFileSync(path.join(out, "stars.json"), "utf8")) ?? {}; } catch { return; }
  try { kept = JSON.parse(fs.readFileSync(path.join(out, "captions-kept.json"), "utf8")) ?? {}; } catch {}
  const ids = Object.keys(stars).filter((id) => /^[\w-]{11}$/.test(id)), t = Date.now();
  let asked = 0;
  for (const id of ids) {
    const k = kept[id];
    if (k && (k.cap.length || t - Date.parse(k.at) < 7 * 24 * HOUR_MS)) continue;
    if (asked++ >= 6) break;
    // none only when it has no subtitles at all; tracks it couldn't read (YouTube said 429) are asked next run
    try { const e = await askPlayer(id); if (e.cap.length || !e.tracks) kept[id] = { at: e.at, cap: e.cap }; } catch {}
    await new Promise((ok) => setTimeout(ok, 1500));
  }
  kept = Object.fromEntries(ids.filter((id) => kept[id]).map((id) => [id, kept[id]]));   // unstarred ones go
  put("captions-kept.json", JSON.stringify(kept) + "\n");
  const send = Object.entries(kept).filter(([, v]) => v.cap.length).map(([id, v]) => [id, v.cap]);
  const size = (e) => Buffer.byteLength(JSON.stringify(Object.fromEntries(e)));
  while (send.length && size(send) > 4.8 * 1024 * 1024) send.splice(send.indexOf(send.reduce((a, b) => (size([b]) > size([a]) ? b : a))), 1);
  put("captions.json", JSON.stringify(Object.fromEntries(send)) + "\n");
}
// list.json: 熱門's list worked out from trends.json, feeds.json and topics.json (list.js), for Nook to draw
function writeList() {
  const read = (n) => { try { return JSON.parse(fs.readFileSync(path.join(out, n), "utf8")); } catch { return null; } };
  put("list.json", JSON.stringify(require("./list.js").buildList(read("trends.json"), read("feeds.json"), read("topics.json"))) + "\n");
}
// sent to the site's backend (push.js; nothing without its key file), said in last.log (this run's stdout)
const pushed = (names) => require("./push.js").push(out, names).then((line) => console.log(line), (e) => console.log(`送後端：${e.message ?? e}`));
// --topics / --videos: said in status.json's part, sent at the start and the end, so Nook shows 更新中 meanwhile
const part = (what, run, names) => { status({ part: { what, started, finished: null } });
  return pushed(["status"]).then(run).catch(() => {}).then(() => status({ part: { what, started, finished: now() } }))
    .then(() => pushed([...names, "status"])).catch(() => {}).finally(() => process.exit(0)); };
// --run-poll: all is the scheduled job run now (one already running takes it, none twice), topics
// and videos this script's own run of them, in this job (launchd starts no second one while it runs: what is asked
// meanwhile is one run after it)
function runNow(what) {
  // the scheduled run going (started under 30 minutes ago, not finished) does topics and videos too: it takes this one
  let st = {}; try { st = JSON.parse(fs.readFileSync(path.join(out, "status.json"), "utf8")) ?? {}; } catch {}
  if (what !== "all" && st.started && !st.finished && Date.now() - Date.parse(st.started) < 30 * 60000) return console.log("現在更新：整輪正在跑，併進去");
  if (what !== "all") return spawnSync(process.execPath, [__filename, `--${what}`], { stdio: "inherit", timeout: 15 * 60000, windowsHide: true });
  if (process.platform === "darwin") return spawnSync("/bin/launchctl", ["kickstart", `gui/${process.getuid()}/org.quarktech.nook.trend`], { stdio: "inherit" });
  if (process.platform === "win32") return spawnSync(path.join(process.env.WINDIR || "C:\\Windows", "System32", "schtasks.exe"), ["/Run", "/TN", "nook-trend"], { stdio: "inherit", windowsHide: true });
  console.log("現在更新：這個系統沒有熱門的排程（只有 macOS、Windows）");
}
// 深入查 from Nook is done at home (#625): the backend keeps the ask and wakes #nook's fact-checker, which researches and
// hands in the page itself; nothing here.
if (RUN_POLL) require("./push.js").poll(out).then((what) => {
  if (what) { console.log(`${now()} 現在更新：${what}`); runNow(what); }
}).catch((e) => console.log(`${now()} 現在更新：${e.message ?? e}`)).finally(() => process.exit(0));
else if (PLAYER !== null) playerExtra(PLAYER).catch(() => process.stdout.write("{}")).finally(() => process.exit(0));
else if (VIDEOS_ONLY) part("videos", videos, ["videos"]);
else if (TOPICS_ONLY) part("topics", () => topics().catch(() => {}).then(writeList), ["topics", "list"]);
else if (LIST_ONLY) { writeList(); process.exit(0); }
else if (PUSH_ONLY) pushed().finally(() => process.exit(0));
else if (CAPTIONS_ONLY) captions().catch(() => {}).then(() => pushed(["captions"])).finally(() => process.exit(0));
else feeds().catch(() => {}).then(topics).catch(() => {}).then(videos).catch(() => {}).then(writeList).catch(() => {}).then(captions).catch(() => {}).finally(async () => {
  status({ started, finished: now(), ok: !error, error });
  await pushed();
  process.exit(error ? 1 : 0);
});
