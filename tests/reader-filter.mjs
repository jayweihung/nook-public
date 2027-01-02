// node --test tests/reader-filter.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";

const src = readFileSync(new URL("../web/reader.js", import.meta.url), "utf8");
const matches = runInNewContext(src.slice(src.indexOf("function sideMatches("), src.indexOf("function drawSide()")) + "\nsideMatches");

test("本書側欄依原文、筆記或書籤標籤找，英文不分大小寫", () => {
  assert.ok(matches({ quote: "CMOS Design" }, "cmos"));
  assert.ok(matches({ text: "舊劃線" }, "劃線"));
  assert.ok(matches({ quote: "x", note: "回頭再看" }, "再看"));
  assert.ok(matches({ label: "第 12 頁" }, "12"));
  assert.ok(matches({ quote: "長".repeat(350) + "尾巴" }, "尾巴"));
  assert.ok(matches({}, ""));
  assert.equal(matches({ quote: "電", note: "路" }, "電路"), false);
  assert.equal(matches({ color: "red" }, "red"), false);
});

test("切分頁保留關鍵字，能疊加顏色、清空、跳回原頁", () => {
  const element = () => ({
    children: [], style: {}, setAttribute() {}, querySelector() { return null; },
    append(...xs) { this.children.push(...xs); },
    replaceChildren(...xs) { this.children = xs; },
    get childElementCount() { return this.children.length; },
  });
  const nodes = { sideq: { value: "" }, sidelist: element(), sidecolors: element(),
    side: { querySelectorAll: () => [] } };
  const marks = new Map([
    [1, { page: 1, color: "green", quote: "CMOS", note: "查證" }],
    [2, { page: 2, color: "blue", quote: "電壓", note: "看 CMOS" }],
    [3, { page: 3, color: "blue", text: "CMOS" }],
    [4, { page: 4, color: "blue", quote: "電流" }],
    [5, { page: 5, color: "green", quote: "電阻", note: "補充" }],
  ]);
  const pages = [];
  const code = src.slice(src.indexOf("function cfiSteps("), src.indexOf("// ---- 改刪劃線"));
  const tab = runInNewContext(code + "\n(t) => { sideTab = t; drawSide(); }", {
    $: (id) => nodes[id], document: { createElement: element }, marks,
    COLORS: { green: "green", blue: "blue" }, COLOR_NAMES: {}, kind: "pdf",
    bms: [{ label: "第 17 頁", page: 17 }], bmBusy: false, icon() {},
    editing: null, sideTab: "highlight", sideColor: null, dayOf() {},
    canEdit: () => false, tellTyping() {}, clip: (s) => s,
    leap() {}, atOf: (x) => x.page, jump: (p) => pages.push(p),
  });
  const search = (s) => { nodes.sideq.value = s; nodes.sideq.oninput(); };
  const list = nodes.sidelist;
  search(" cMoS ");
  assert.equal(list.childElementCount, 1);
  tab("note");
  assert.equal(list.childElementCount, 2);
  nodes.sidecolors.children[2].onclick();
  assert.equal(list.childElementCount, 1);
  const click = () => list.children[0].onclick({ target: { closest: () => null } });
  click();
  list.querySelector = (selector) => selector === "textarea" ? {} : null;
  tab("note");
  assert.equal(nodes.sideq.disabled, true);
  list.querySelector = () => null;
  tab("bookmark");
  assert.equal(nodes.sideq.disabled, false);
  assert.equal(list.children[0].className, "empty");
  search("");
  click();
  assert.deepEqual(pages, [2, 17]);
});

test("全文和側欄搜尋保留輸入的專有名詞", () => {
  const html = readFileSync(new URL("../web/reader.html", import.meta.url), "utf8");
  for (const id of ["findq", "sideq"]) {
    const input = html.match(new RegExp(`<input id="${id}"[^>]*>`))?.[0];
    assert.match(input, /autocorrect="off"/);
    assert.match(input, /autocapitalize="off"/);
    assert.match(input, /spellcheck="false"/);
  }
});
