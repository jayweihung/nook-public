// node --test tests/reader-history.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";

const src = readFileSync(new URL("../web/reader.js", import.meta.url), "utf8");
function reader(kind = "pdf") {
  const buttons = {};
  const $ = (id) => buttons[id] ??= { hidden: true, lastElementChild: {}, setAttribute() {} };
  const page = new EventTarget();
  const code = src.slice(src.indexOf("let here ="), src.indexOf("function showBm()"));
  const key = src.slice(src.indexOf("function onKey("), src.indexOf('document.addEventListener("keydown", onKey)'));
  const api = runInNewContext(code + key + `
    jump = (at) => setHere(at);
    ({ setHere, leap, onKey, place: () => here, delay: () => {jump = () => {};}, near: () => {jump = (at) => setHere({ ...at, cfi: at.cfi + "+" });} })
  `, { $, kind, document: page, showBm() {}, stopQuote() {}, isE: () => false });
  return { ...api, $, key: (key, mods) => api.onKey({ key, ...mods, target: {}, preventDefault() {} }) };
}

test("PDF 回原頁後，前往可以再看剛才的圖", () => {
  const r = reader();
  r.setHere({ page: 12 });
  r.leap();
  r.setHere({ page: 40 });
  r.$("back").onclick();
  assert.equal(r.place().page, 12);
  assert.equal(r.$("forward").hidden, false);
  r.$("forward").onclick();
  assert.equal(r.place().page, 40);
  assert.equal(r.$("forward").hidden, true);
});

test("EPUB 連跳兩層再往返，保留每一章", () => {
  const r = reader("epub");
  r.setHere({ cfi: "a", pct: 4 });
  for (const [cfi, pct] of [["b", 30], ["c", 68]]) {
    r.leap(true);
    r.setHere({ cfi, pct });
  }
  r.key("[", { metaKey: true });
  assert.equal(r.place().cfi, "b");
  assert.equal(r.$("forward").lastElementChild.textContent, "前往 68%");
  r.key("ArrowLeft", { altKey: true });
  assert.equal(r.place().cfi, "a");
  r.key("]", { ctrlKey: true });
  assert.equal(r.place().cfi, "b");
  r.key("ArrowRight", { altKey: true });
  assert.equal(r.place().cfi, "c");
});

test("回去後同頁不清除前進，跳到新頁才換路", () => {
  const r = reader();
  r.setHere({ page: 12 });
  r.leap();
  r.setHere({ page: 40 });
  r.$("back").onclick();
  r.leap();
  r.setHere({ page: 12 });
  assert.equal(r.$("forward").hidden, false);
  r.leap();
  r.setHere({ page: 60 });
  assert.equal(r.$("forward").hidden, true);
  r.$("back").onclick();
  assert.equal(r.place().page, 12);
});

test("換頁沒成功時仍保留原位置", () => {
  const r = reader();
  r.setHere({ page: 3 });
  r.leap();
  r.setHere({ page: 7 });
  r.delay();
  r.$("back").onclick();
  assert.equal(r.place().page, 7);
  assert.equal(r.$("back").hidden, false);
  assert.equal(r.$("forward").hidden, true);
});

test("EPUB 重新排版後落點差一點，回去過的那筆也不留著", () => {
  const r = reader("epub");
  r.setHere({ cfi: "a", pct: 4 });
  r.leap(true);
  r.setHere({ cfi: "b", pct: 30 });
  r.near();
  r.$("back").onclick();
  assert.equal(r.place().cfi, "a+");
  assert.equal(r.$("back").hidden, true);
  assert.equal(r.$("forward").hidden, false);
});

test("回去後自己翻到要前往的那頁，前往就收掉", () => {
  const r = reader();
  r.setHere({ page: 12 });
  r.leap();
  r.setHere({ page: 14 });
  r.$("back").onclick();
  r.setHere({ page: 13 });
  assert.equal(r.$("forward").hidden, false);
  r.setHere({ page: 14 });
  assert.equal(r.$("forward").hidden, true);
});
