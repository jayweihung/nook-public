// What fetch.js made, sent to your site's backend (<origin>/api/v1/trend, the origin in <trend folder>/sync-origin),
// so Nook on the desktop and the phone reads it from there. The
// write key: the file named on the first line of <trend folder>/push-key (yours, local, not in git; the key file
// itself private: folder 700, file 600, never in git, a synced folder or the launchd plist); no push-key, no origin or
// no key: nothing is sent. Only the key's qtk_ prefix is ever printed. A file sent before with the same text isn't sent
// again (pushed.json: the site counts requests per IP, Nook's too).
// 把抓到的結果送到自己網站的後端；金鑰檔的位置寫在 trend/push-key（沒有就不送），log 只印 qtk_ 開頭。
"use strict";
const fs = require("fs"), path = require("path"), os = require("os"), crypto = require("crypto");
const line = (file) => { try { return fs.readFileSync(file, "utf8").split("\n")[0].trim(); } catch { return ""; } };
const SNAPSHOTS = ["feeds", "topics", "trends", "videos", "status", "list", "captions"];
const sha = (s) => crypto.createHash("sha1").update(s).digest("hex");
// out: the trend folder (fetch.js); names: which snapshots (all by default).
// Gives a line for last.log.
// the site and its write key -> { origin, key }, or why not (a line for last.log)
// a temp file per process: a --topics push and the scheduled one may write at once (Windows refuses a shared one)
const write = (out, name, text) => { const tmp = path.join(out, `${name}.${process.pid}.tmp`); fs.writeFileSync(tmp, text); fs.renameSync(tmp, path.join(out, name)); };
function site(out) {
  const origin = line(path.join(out, "sync-origin")).replace(/\/+$/, ""), keyFile = line(path.join(out, "push-key")).replace(/^~(?=[\\/]|$)/, os.homedir());
  if (!/^https?:\/\//.test(origin) || !keyFile) return "沒有 sync-origin 或 push-key";
  // the key is sent in the clear over http: only to this computer itself (the tests' stand-in)
  if (!/^https:\/\//.test(origin) && !/^http:\/\/(127\.0\.0\.1|localhost)(:\d+)?$/.test(origin)) return "sync-origin 要 https";
  let key;
  try { key = fs.readFileSync(keyFile, "utf8").trim(); } catch { return "沒有金鑰檔"; }
  if (!/^qtk_\S+$/.test(key)) return "金鑰檔不是 qtk_ 開頭";
  return { origin, key };
}
async function push(out, names = SNAPSHOTS) {
  const s = site(out);
  if (typeof s === "string") return `送後端：${s}，不送`;
  const { origin, key } = s;
  let done = {};
  try { done = JSON.parse(fs.readFileSync(path.join(out, "pushed.json"), "utf8")); } catch {}
  const sent = [], failed = [];
  const send = async (method, url, body, what) => {
    try {
      const r = await fetch(`${origin}/api/v1/trend${url}`, { method, body, signal: AbortSignal.timeout(60000),
        headers: { authorization: `Bearer ${key}`, "content-type": "application/json" } });
      if (!r.ok) { failed.push(`${what} ${r.status}`); return false; }
      sent.push(what); return true;
    } catch (e) { failed.push(`${what} ${e.cause?.code ?? e.name}`); return false; }
  };
  for (const n of names) {
    let text;
    try { text = fs.readFileSync(path.join(out, `${n}.json`), "utf8"); } catch { continue; }
    const h = sha(text);
    if (done[n] !== h && await send("PUT", `/snapshots/${n}`, text, n)) done[n] = h;
  }
  write(out, "pushed.json", JSON.stringify(done) + "\n");
  return `送後端（金鑰 ${key.slice(0, 4)}…）：${sent.length ? `送了 ${sent.join("、")}` : "沒有新的"}${failed.length ? `；沒送成：${failed.join("、")}` : ""}`;
}
// 現在更新 from elsewhere (Nook, the phone): GET /api/v1/trend/run (the write key) says the last one asked for,
// { run: { what, at } | null, topics: { hot_topic, video_topic, muted_topic } }, 304 when nothing changed since its
// ETag (run-seen.json). The topics go to topics-site.json (fetch.js reads them before its own files). -> the
// run to do now: "topics", "videos" or "all", only one asked for after the last one done and in the last 10
// minutes; any other what is never run (a write key can put anything there); null: none.
// 別處按的「現在更新」：問後端，有新的才跑；what 只認三個值
const RUNS = ["topics", "videos", "all"];
async function poll(out) {
  const s = site(out);
  if (typeof s === "string") throw new Error(s);
  let seen = {};
  try { seen = JSON.parse(fs.readFileSync(path.join(out, "run-seen.json"), "utf8")) ?? {}; } catch {}
  const r = await fetch(`${s.origin}/api/v1/trend/run`, { signal: AbortSignal.timeout(20000),
    headers: { authorization: `Bearer ${s.key}`, ...(seen.etag && fs.existsSync(path.join(out, "topics-site.json")) ? { "if-none-match": seen.etag } : {}) } });
  // unchanged: topics-site.json still says what the site has (fetch.js trusts it for an hour from its time)
  if (r.status === 304) { try { const f = path.join(out, "topics-site.json"), n = new Date(); fs.utimesSync(f, n, n); } catch {} return null; }
  if (!r.ok) throw new Error(`後端回 ${r.status}`);
  const j = await r.json();
  const list = (v) => (Array.isArray(v) ? v.map((x) => String(typeof x === "string" ? x : x?.key ?? "").trim()).filter(Boolean) : null);
  const t = j?.topics, topics = t && { hot_topic: list(t.hot_topic), video_topic: list(t.video_topic), muted_topic: list(t.muted_topic) };
  // what you played and starred in Nook or the phone (fetch.js: suggestions, captions); a site without them: left out
  const videos = (v, n) => (Array.isArray(v) ? v.filter((x) => /^[\w-]{11}$/.test(x?.id ?? "")).slice(0, n)
    .map((x) => ({ id: x.id, title: String(x.title ?? "").slice(0, 300), channel: String(x.channel ?? "").slice(0, 100), at: Number(x.at) || 0 })) : undefined);
  if (topics && Object.values(topics).every(Boolean)) write(out, "topics-site.json", JSON.stringify({ ...topics, history: videos(j.history, 300), fav_video: videos(j.fav_video, 1000) }) + "\n");
  const at = Number(j?.run?.at) || 0, last = Number(seen.at) || 0, what = String(j?.run?.what ?? "");
  // an at ahead of this clock by over a minute is not believed: kept, it would hold back every later one
  const ok = at > last && at < Date.now() + 60000, todo = ok && RUNS.includes(what) && Date.now() - at < 10 * 60000 ? what : null;
  write(out, "run-seen.json", JSON.stringify({ etag: r.headers.get("etag") ?? "", at: ok ? at : last }) + "\n");
  return todo;
}
module.exports = { push, poll, SNAPSHOTS };
