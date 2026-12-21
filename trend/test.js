// Tests for 熱門's list (list.js), its push to the site's backend and its asking the site for 現在更新 (push.js), without
// the network:
// node trend/test.js (macOS, Linux, Windows; Node 18+). The backend is a stand-in on 127.0.0.1.
const assert = require("assert/strict"), fs = require("fs"), os = require("os"), path = require("path"), http = require("http");
const MOD = __dirname;
const { buildList } = require(path.join(MOD, "list.js"));

// the list: the same story on two sites is one card, each card has its subject, my topics are their own
const hn = (title, url) => ({ title, url, points: 120, comments: 30, first: "2026-11-18T10:00:00Z" });
const L = buildList(
  { results: [{ topic: "Solid topic", evidence_urls: ["https://a.example/1"], engagement: { hackernews: { points: 900, comments: 80 } } }] },
  { since: "2026-11-17T00:00:00Z", hn: [hn("OpenAI releases new GPT model for coding", "https://hn.example/1"), hn("Cited elsewhere", "https://a.example/1")],
    reddit: [{ title: "OpenAI releases new GPT model for coding agents", url: "https://r.example/1", score: 5000, comments: 900, subreddit: "r/technology" }],
    ptt: [{ title: "[情報] 中職今天的比賽", url: "https://ptt.example/1", score: 120, board: "Baseball" }] },
  { items: { 台積電: { hn: [hn("TSMC opens a new fab in Arizona", "https://hn.example/2")] } } });
assert.equal(L.rows[0].topic, "Solid topic");
assert.equal(L.rows[0].line, "HN 900 分 · 80 留言");
assert(!L.rows.some((r) => r.topic === "Cited elsewhere"), "a story a topic already cites is left out");
const gpt = L.rows.find((r) => r.feed === "HN" && /GPT/.test(r.topic));
assert.equal(gpt.cat, "AI");
assert.equal(gpt.also?.[0]?.feed, "Reddit", "the same story on Reddit joins the HN card");
assert.equal(L.rows.find((r) => r.feed === "PTT").cat, "體育");
assert.equal(L.topics["台積電"][0].q, "台積電");
assert(L.rows.every((r) => !("key" in r)), "no Set left in what is written");
assert.equal(JSON.parse(JSON.stringify(L)).rows.length, L.rows.length);

// the push: every snapshot once, the same text not again, no key file: nothing sent, the key never printed
(async () => {
  const got = []; let run;
  const srv = http.createServer((q, r) => { r.setHeader("connection", "close"); let b = ""; q.on("data", (c) => (b += c)); q.on("end", () => {
    if (q.url === "/api/v1/trend/run") { got.run = q.headers["if-none-match"]; if (got.run === "e1") { r.writeHead(304); return r.end(); }
      r.writeHead(200, { etag: "e1" }); return r.end(JSON.stringify(run)); }
    got.push(`${q.method} ${q.url} ${q.headers.authorization}`); r.writeHead(/^Bearer qtk_/.test(q.headers.authorization) ? 200 : 401); r.end("{}"); }); });
  await new Promise((ok) => srv.listen(0, "127.0.0.1", ok));
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "trend-")), out = path.join(tmp, "trend"), key = path.join(tmp, "key");
  fs.mkdirSync(out);
  for (const n of ["feeds", "list"]) fs.writeFileSync(path.join(out, `${n}.json`), `{"n":"${n}"}`);
  fs.writeFileSync(key, "qtk_secretvalue\n");
  fs.writeFileSync(path.join(out, "sync-origin"), `http://127.0.0.1:${srv.address().port}\n`); fs.writeFileSync(path.join(out, "push-key"), `${key}\n`);
  const { push } = require(path.join(MOD, "push.js"));
  const line1 = await push(out);
  assert.deepEqual(got.map((g) => g.split(" ").slice(0, 2).join(" ")), ["PUT /api/v1/trend/snapshots/feeds", "PUT /api/v1/trend/snapshots/list"]);
  assert(!line1.includes("secretvalue") && line1.includes("qtk_"), line1);
  assert.equal((await push(out)).endsWith("沒有新的"), true, "unchanged: not sent again");
  assert.equal(got.length, 2);

  // 現在更新 from Nook: a new run of one of the three is done once, the topics kept; anything else, an old one, or 304: nothing
  const { poll } = require(path.join(MOD, "push.js")), seen = () => JSON.parse(fs.readFileSync(path.join(out, "run-seen.json"), "utf8"));
  run = { run: { what: "videos", at: Date.now() }, topics: { hot_topic: ["台積電", { key: "AI" }], video_topic: ["jazz"], muted_topic: [] } };
  assert.equal(await poll(out), "videos");
  assert.deepEqual(JSON.parse(fs.readFileSync(path.join(out, "topics-site.json"), "utf8")), { hot_topic: ["台積電", "AI"], video_topic: ["jazz"], muted_topic: [] });
  assert.equal(got.run, undefined, "no etag the first time");
  assert.equal(await poll(out), null, "304: nothing to do");
  assert.equal(got.run, "e1");
  fs.writeFileSync(path.join(out, "run-seen.json"), JSON.stringify({ etag: "", at: seen().at }));
  assert.equal(await poll(out), null, "the same run is not done twice");
  run = { run: { what: "rm -rf", at: Date.now() + 1 }, topics: {} };
  fs.writeFileSync(path.join(out, "run-seen.json"), "{}");
  assert.equal(await poll(out), null, "only topics, videos or all");
  assert.equal(JSON.parse(fs.readFileSync(path.join(out, "topics-site.json"), "utf8")).video_topic[0], "jazz", "no lists: the last ones kept");
  run = { run: { what: "all", at: Date.now() - 11 * 60000 }, topics: {} };
  fs.writeFileSync(path.join(out, "run-seen.json"), "{}");
  assert.equal(await poll(out), null, "pressed over 10 minutes ago: not run now");
  run = { run: { what: "all", at: Date.now() }, topics: {} };
  fs.writeFileSync(path.join(out, "run-seen.json"), "{}");
  assert.equal(await poll(out), "all");
  run = { run: { what: "all", at: Date.now() + 3600000 }, topics: {} };
  const before = seen().at;
  assert.equal(await poll(out), null, "an at an hour ahead: not run");
  assert.equal(seen().at, before, "and not kept, or it would hold back the next one");
  assert(got.every((g) => !g.includes("/run")), "the poll sends nothing");
  // what was played and starred in Nook (fetch.js's suggestions and captions): only video ids, the text cut short
  run = { run: null, topics: { hot_topic: [], video_topic: [], muted_topic: [] }, fav_video: [{ id: "abcdefghijk", title: 7 }],
    history: [{ id: "abcdefghijk", title: "t", channel: "c", at: 5, extra: "x" }, { id: "../../etc/x" }, "abcdefghijk"] };
  fs.writeFileSync(path.join(out, "run-seen.json"), "{}");
  assert.equal(await poll(out), null);
  const site = JSON.parse(fs.readFileSync(path.join(out, "topics-site.json"), "utf8"));
  assert.deepEqual(site.history, [{ id: "abcdefghijk", title: "t", channel: "c", at: 5 }]);
  assert.deepEqual(site.fav_video, [{ id: "abcdefghijk", title: "7", channel: "", at: 0 }]);

  fs.writeFileSync(path.join(out, "push-key"), `${path.join(tmp, "none")}\n`);
  assert.match(await push(out), /沒有金鑰檔/);
  fs.writeFileSync(path.join(out, "push-key"), `${key}\n`); fs.writeFileSync(path.join(out, "sync-origin"), "http://example.com\n");
  assert.match(await push(out), /要 https/, "the key never in the clear to another computer");
  fs.rmSync(path.join(out, "push-key"));
  assert.match(await push(out), /沒有 sync-origin 或 push-key/);
  srv.close(); fs.rmSync(tmp, { recursive: true, force: true });
  console.log("trend: ok");
})().catch((e) => { console.error(e); process.exit(1); });
