// node --test tests/reader-quote.mjs
// 只接閱讀器已有的事件與找原句流程。用假的書頁延後回覆，不需要啟動 WebView。
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";

const src = readFileSync(new URL("../web/reader.js", import.meta.url), "utf8");
function part(start, end) {
  const a = src.indexOf(start);
  const b = src.indexOf(end, a + 1);
  assert.ok(a >= 0 && b > a, start);
  return src.slice(a, b);
}

function open() {
  const page = new EventTarget();
  const frame = new EventTarget();
  const label = {};
  const jumps = [];
  const progress = [];
  let answer;
  const waiting = new Promise((resolve) => { answer = resolve; });
  const { result, sendPlace } = runInNewContext([
    part("function status(", "function send("),
    part("const stay =", "function showBack("),
    part("const quote = clip(", "function textIndex("),
    src.match(/rendition\.on\("keydown".*$/m)[0],
    "findQuote = () => waiting; ({ result: goQuote(), sendPlace });",
  ].join("\n"), {
    document: page, rendition: { on: (k, f) => frame.addEventListener(k, f) },
    $: () => label, q: new URLSearchParams("quote=sample"), clip: String, squash: String,
    leaping: 0, findRun: 0, onKey() {}, turn() {}, setTimeout() {}, waiting,
    send: (msg) => progress.push(msg), findGo: (hit) => jumps.push(hit.page),
  });
  return { page, frame, label, jumps, answer, result, progress, sendPlace };
}

test("EPUB 書頁內按鍵後，舊引文晚回不跳頁", async () => {
  const r = open();
  r.frame.dispatchEvent(new Event("keydown"));
  r.answer({ page: 40 });
  await r.result;
  assert.deepEqual(r.jumps, []);
});

test("外層翻頁取消找原句，不清掉後來的提示", async () => {
  const r = open();
  r.page.dispatchEvent(new Event("wheel"));
  r.label.textContent = "這一頁還沒載入";
  r.answer(null);
  await r.result;
  assert.equal(r.label.textContent, "這一頁還沒載入");
});

test("跳到引文不記進度，EPUB 內頁按鍵後恢復記錄", async () => {
  const r = open();
  r.answer({ page: 40 });
  await r.result;
  r.sendPlace({ page: 40 });
  r.frame.dispatchEvent(new Event("keydown"));
  r.sendPlace({ page: 41 });
  assert.deepEqual(r.progress.map((m) => [m.page, !!m.jump]), [[40, true], [41, false]]);
});

test("沒操作時仍跳到命中的原句，沒找到才顯示提示", async () => {
  const r = open();
  r.answer({ page: 42 });
  await r.result;
  assert.deepEqual(r.jumps, [42]);
  assert.equal(r.label.textContent, "");
  const miss = open();
  miss.answer(null);
  await miss.result;
  assert.match(miss.label.textContent, /找不到/);
});

test("還在找時別處先寫了提示，取消不清掉", async () => {
  const r = open();
  r.label.textContent = "這一頁還沒載入";
  r.page.dispatchEvent(new Event("wheel"));
  assert.equal(r.label.textContent, "這一頁還沒載入");
  r.answer(null);
  await r.result;
});
