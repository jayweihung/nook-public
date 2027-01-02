// 閱讀器（#311 第 1 步，設計 1215-0040）：依 ?book=<id>&kind=pdf|epub 開 nook://app/book/<id>。
// 書裡來的字（書名、連結網址、錯誤訊息）一律用 textContent 放，不用 innerHTML。
// 外部連結不開，只把網址顯示在上方讓使用者自己複製。
import * as pdfjs from "./pdf.mjs";

const MAX_TEXT = 4000; // selection／note 上限，跟 Rust 的 Msg 白名單一樣
const MAX_CFI = 500; // 跟後端 SeenBook 一樣
const MAX_HREF = 500;
const MAX_UNZIPPED = 500 * 1024 * 1024; // EPUB 全部解開最多 500 MB
const MAX_ENTRIES = 5000; // EPUB 裡最多幾個檔
const MAX_CSS = 1024 * 1024; // 書的 CSS：單檔、整本合計都最多 1 MB，超過的檔不套

const $ = (id) => document.getElementById(id);

function status(text, bad) {
  $("status").textContent = text;
  $("status").title = text;
  $("status").className = bad ? "bad" : "";
}

function send(msg) {
  if (window.ipc) window.ipc.postMessage(JSON.stringify(msg));
}

// 用 code point 切，跟 Rust 的 chars().count() 算法一樣
const clip = (s, n) => Array.from(s).slice(0, n).join("");

// 主頁和書頁被 CSP 擋下的資源，數給使用者看（書想連外面）
const blocked = [];
function onViolation(e) {
  if (e.violatedDirective === "base-uri") return; // epub.js 每章自己加的 <base>，照擋，但不是書想連外面
  blocked.push(e.violatedDirective + " " + (e.blockedURI || "inline"));
  console.warn("CSP 擋下：", e.violatedDirective, e.blockedURI);
  status("已擋下 " + blocked.length + " 個書裡的外部資源或腳本");
  $("status").title = blocked.join("\n");
}
document.addEventListener("securitypolicyviolation", onViolation);

function showExternal(url) {
  status("外部連結沒開，網址：" + clip(url, 500));
}

const q = new URLSearchParams(location.search);
const kind = q.get("kind");
const okCfi = (c) => typeof c === "string" && c.startsWith("epubcfi(") && c.length <= MAX_CFI;

let turn = () => {};
$("prev").onclick = () => turn(-1);
$("next").onclick = () => turn(1);
// 快捷鍵跟網頁版 useReaderKeyboard 一樣：←→ 翻頁、↑↓ 空白鍵翻頁（捲動時往下捲）、B 書籤、T 目錄、F 全螢幕、+ - 縮放、
// ⌘F／Ctrl+F 搜尋、⌘G 下一個、Esc 收起（沒東西可收就離開全螢幕）
function onKey(e) {
  if (e.key === "Escape") {
    const open = ["hlbar", "lkcard", "menu", "tocside", "findside"].some((i) => !$(i).hidden);
    hideBar();
    hideCard();
    openMenu(false);
    openLeft(null);
    if (!open) send({ kind: "fullscreen", on: false });
    return;
  }
  const on = (sel) => e.target.closest && e.target.closest(sel);
  const mod = (e.metaKey || e.ctrlKey) && !e.altKey;
  if (mod && (e.key === "f" || e.key === "F")) return e.preventDefault(), openLeft("find", true);
  if (mod && (e.key === "g" || e.key === "G")) return e.preventDefault(), goHit(hitAt + (e.shiftKey ? -1 : 1));
  if (mod && (e.key === "=" || e.key === "+")) return e.preventDefault(), setZoom(zoom + ZOOM.step);
  if (mod && e.key === "-") return e.preventDefault(), setZoom(zoom - ZOOM.step);
  if (isE(e) && !e.repeat && !on("input, textarea") && explainPick()) return e.preventDefault();
  if (on("#hlbar, input, textarea")) return; // 在打字，不當快捷鍵
  if ((mod && e.key === "[") || (e.altKey && e.key === "ArrowLeft")) return e.preventDefault(), revisit(trail);
  if ((mod && e.key === "]") || (e.altKey && e.key === "ArrowRight")) return e.preventDefault(), revisit(ahead);
  if (e.metaKey || e.ctrlKey || e.altKey) return;
  if (e.key === "ArrowLeft") turn(-1);
  if (e.key === "ArrowRight") turn(1);
  if (e.key === "b" || e.key === "B") toggleBm();
  if (e.key === "t" || e.key === "T") openLeft("toc", $("tocside").hidden);
  if ((e.key === "f" || e.key === "F") && !e.repeat) fullscreen();
  if (e.key === "=" || e.key === "+") setZoom(zoom + ZOOM.step);
  if (e.key === "-") setZoom(zoom - ZOOM.step);
  if (!on("aside") && !(e.key === " " && on("button"))) scrollKey(e);
}
document.addEventListener("keydown", onKey);
// 注音輸入法開著時 key 是「ㄍ」，看按的是哪一顆
const isE = (e) => !e.metaKey && !e.ctrlKey && !e.altKey && (e.code === "KeyE" || e.key === "e" || e.key === "E");
// 選了字、工具列開著：按 E 就是按「講解」。Mac 的 EPUB 頁收不到按鍵（WKWebView 不跑書頁裡的 listener），由 Rust 叫 window.nook.explain()
function explainPick() {
  if ($("hlbar").hidden || !pick || document.activeElement?.matches("input, textarea")) return false;
  $("hlask").click();
  return true;
}

// ---- 劃線 ----

// 四色（跟網頁版一樣）；工具列色塊和 PDF 色塊都用這裡的值
// 跟網頁版 useEpubHighlights 同色
const COLORS = Object.freeze({ yellow: "#facc15", green: "#4ade80", red: "#f87171", blue: "#60a5fa" });
const COLOR_NAMES = { yellow: "黃", green: "綠", red: "紅", blue: "藍" };
const isColor = (c) => typeof c === "string" && Object.hasOwn(COLORS, c);
for (const b of document.querySelectorAll("#hlbar [data-color]")) b.style.background = COLORS[b.dataset.color];

// 要畫的劃線：同一處（PDF 同頁、同字、同第幾個；EPUB 同 cfi）只留一筆。repaint 由打開的書換成真的
const marks = new Map();
let repaint = () => {};
function addMark(h) {
  marks.set(h.cfi || h.page + "\n" + (h.nth || 0) + "\n" + h.text, h);
  drawSide();
}

// Rust 用 evaluate_script 叫 window.nook.paint([...])；書還沒開好就先記著，開好再畫。
// list 是外面來的：每個欄位都檢查型別，不合的那筆略過。quote、note 是側欄要列的字
function paint(list) {
  if (!Array.isArray(list)) return;
  for (const h of list.slice(0, 20000)) {
    if (!h || typeof h !== "object" || !isColor(h.color)) continue;
    if (typeof h.id !== "string" && !Number.isSafeInteger(h.id)) continue;
    const words = {
      quote: typeof h.quote === "string" ? clip(h.quote, MAX_TEXT) : "",
      note: typeof h.note === "string" ? clip(h.note, MAX_TEXT) : "",
      at: typeof h.at === "string" && h.at.length <= 40 ? h.at : "",
    };
    if (kind === "epub") {
      if (okCfi(h.cfi)) addMark({ id: h.id, color: h.color, cfi: h.cfi, ...words });
    } else if (Number.isSafeInteger(h.page) && h.page >= 1 && typeof h.text === "string" && h.text.trim()) {
      const nth = Number.isSafeInteger(h.nth) && h.nth > 0 ? h.nth : 0;
      addMark({ id: h.id, color: h.color, page: h.page, nth, text: clip(h.text, MAX_TEXT), ...words });
    }
  }
  repaint();
}
// 手機把整頁往上移、讓選的那段露在 Natasha 上面：頁尾的進度條先收起來。回選的那段在哪（上緣、下緣）和頁尾那條的底色 r、g、b
function lift(on) {
  document.body.classList.toggle("lift", on === true);
  const rgb = getComputedStyle($("foot")).backgroundColor.match(/[\d.]+/g) || [0, 0, 0];
  return pickRect && [pickRect.top, pickRect.bottom, ...rgb.slice(0, 3).map(Number)];
}
window.nook = Object.freeze({ paint, links, bookmarks, look, explain: explainPick, lift });

// ---- 書籤和這本的筆記側欄（#523 第 2 步；位置、標籤跟網頁版 bookmarkSpot 一樣，存在後端由 Rust 送） ----
// here：現在這一頁（PDF {page}、EPUB 頁首 {cfi, pct}）；bms：Rust 給的整份書籤。按了書籤鈕先鎖住，等 Rust 交回清單才放開
let here = null;
let bms = [];
let bmBusy = false;
let jump = () => {};
const atOf = (x) => (kind === "epub" ? { cfi: x.cfi } : { page: x.page });
const sameSpot = (a, b) => (kind === "epub" ? a.cfi === b.cfi : a.page === b.page);

// Rust 叫 window.nook.bookmarks([{page|cfi, label}])：外面來的，型別、長度都檢查
function bookmarks(list) {
  if (!Array.isArray(list)) return;
  bms = [];
  for (const b of list.slice(0, 5000)) {
    if (!b || typeof b.label !== "string") continue;
    const ok = kind === "epub" ? okCfi(b.cfi) : Number.isSafeInteger(b.page) && b.page >= 1;
    if (ok) bms.push({ ...atOf(b), label: clip(b.label, 100) });
  }
  bmBusy = false;
  showBm();
  drawSide();
}
function setHere(h) {
  if (Date.now() - leaping < 10e3 && here && !sameSpot(here, h)) {
    leaping = 0;
    if (returning) {
      returning.pop();
      const other = returning === trail ? ahead : trail;
      other.push(from);
      landed = null;
    } else {
      ahead.length = 0;
      if (from) trail.push(from);
      landed = h;
    }
  }
  // 自己翻到或捲到了，也不用再跳到目前位置。
  for (const stack of [trail, ahead]) if (stack.length && sameSpot(stack.at(-1), h)) stack.pop();
  here = h;
  showBm();
  showBack();
}

// ---- 跳走之後「回第 12 頁」：目錄、筆記、搜尋、底下那條、書內連結跳之前先叫 leap()，真的到了別頁才記 ----
// 一直找下一個、翻目錄時路過的地方不記（跳到之後自己沒動過）；書內連結（link）一層一層記
const trail = [], ahead = [];
let returning = null; // 正在從哪邊取位置，等閱讀器確認移動才消耗
let spot = () => here; // PDF 捲動時多記捲到這一頁的哪裡
let leaping = 0; // 什麼時候叫的；跳到同一頁不會換頁，10 秒沒換就不算，不然之後自動翻頁會多一顆「回…」
let from = null; // 這次從哪跳的；null 是路過的，不記
let landed = null; // 上次跳到哪
function leap(link) {
  returning = null;
  leaping = here ? Date.now() : 0;
  from = here && (link || !landed || !sameSpot(landed, here)) ? spot() : null;
}
// 自己又動了：還沒跳成的不算。書頁 iframe 裡的在 down()、keydown 那邊
const stay = () => {
  leaping = 0;
  stopQuote();
};
for (const t of ["pointerdown", "keydown", "wheel"]) document.addEventListener(t, stay, { capture: true, passive: true });
function showBack() {
  for (const [id, verb, at] of [["back", "回", trail.at(-1)], ["forward", "前往", ahead.at(-1)]]) {
    const button = $(id);
    button.hidden = !at;
    if (!at) continue;
    const label = verb + (kind === "epub" ? " " + at.pct + "%" : "第 " + at.page + " 頁");
    button.lastElementChild.textContent = label;
    button.setAttribute("aria-label", label);
  }
}
function revisit(stack) {
  const at = stack.at(-1);
  if (!at) return;
  stay();
  leap(true);
  returning = stack;
  jump(at);
}
$("back").onclick = () => revisit(trail);
$("forward").onclick = () => revisit(ahead);

function showBm() {
  const on = !!here && bms.some((b) => sameSpot(b, here));
  $("bm").title = on ? "拿掉這一頁的書籤（B）" : "這一頁加書籤（B）";
  $("bm").setAttribute("aria-pressed", String(on));
  $("bm").disabled = bmBusy || !here || !window.ipc;
}
function toggleBm() {
  if (bmBusy || !here || !window.ipc) return;
  const on = bms.some((b) => sameSpot(b, here));
  const label = kind === "epub" ? "約 " + here.pct + "%" : "第 " + here.page + " 頁";
  bmBusy = true;
  showBm();
  send(on ? { kind: "unbookmark", ...atOf(here) } : { kind: "bookmark", label, ...atOf(here) });
}
$("bm").onclick = toggleBm;

// 側欄
const NAMES = { highlight: "劃線", note: "筆記", bookmark: "書籤" };
let sideTab = "highlight";
let sideColor = null; // 只看這色的；null 是全部
// 劃線的日期（照這台的時區）：12/17（三），不是今年的前面加年份
function dayOf(at) {
  const d = new Date(at || NaN);
  if (isNaN(d)) return "";
  const two = (n) => String(n).padStart(2, "0");
  const year = d.getFullYear() === new Date().getFullYear() ? "" : d.getFullYear() + "/";
  return year + two(d.getMonth() + 1) + "/" + two(d.getDate()) + "（" + "日一二三四五六"[d.getDay()] + "）";
}
$("notes").onclick = () => {
  $("side").hidden = !$("side").hidden;
  $("notes").setAttribute("aria-expanded", String(!$("side").hidden));
  drawSide();
};
$("side").querySelector("nav").onclick = (e) => {
  const b = e.target.closest("button");
  if (!b) return;
  sideTab = b.dataset.tab;
  for (const x of $("side").querySelectorAll("nav button")) x.setAttribute("aria-pressed", String(x === b));
  drawSide();
};

// EPUB CFI 起點的數字路徑，用來照書中位置排（同網頁版 notesOrder.cfiSteps）
function cfiSteps(cfi) {
  const m = /^epubcfi\((.+)\)$/.exec(cfi);
  if (!m) return [];
  const [base, start = ""] = m[1].replace(/\[[^\]]*\]/g, "").split(",");
  return [...(base + start).matchAll(/[/:](\d+)/g)].map((x) => Number(x[1]));
}
function byPlace(a, b) {
  if (kind !== "epub") return a.page - b.page;
  const x = cfiSteps(a.cfi);
  const y = cfiSteps(b.cfi);
  for (let i = 0; i < Math.min(x.length, y.length); i++) if (x[i] !== y[i]) return x[i] - y[i];
  return x.length - y.length;
}

function row(dot, quote, note, where, onGo) {
  const li = document.createElement("li");
  li.tabIndex = 0;
  if (dot) {
    const d = document.createElement("span");
    d.className = "dot";
    d.style.background = dot;
    li.append(d);
  }
  const body = document.createElement("div");
  body.className = "body";
  const q = document.createElement("div");
  q.className = "q";
  q.textContent = $("sideq").value.trim() ? quote : clip(quote, 300);
  body.append(q);
  if (note) {
    const n = document.createElement("div");
    n.className = "n";
    n.textContent = note;
    body.append(n);
  }
  if (where) {
    const w = document.createElement("div");
    w.className = "where";
    w.textContent = where;
    body.append(w);
  }
  li.append(body);
  li.onclick = (e) => {
    if (!e.target.closest("button")) onGo();
  };
  li.onkeydown = (e) => {
    if (e.key === "Enter") onGo();
  };
  return li;
}

$("sideq").oninput = () => {
  $("sidelist").scrollTop = 0;
  drawSide();
};
$("sideq").onkeydown = (e) => {
  if (e.key === "Escape") e.stopPropagation();
};

function sideMatches(item, query) {
  return !query || [item.quote || item.text || item.label, item.note].some((s) => s?.toLowerCase().includes(query));
}

function drawSide() {
  if ($("side").hidden) return;
  const list = $("sidelist");
  const query = $("sideq").value.trim().toLowerCase();
  list.replaceChildren();
  const go = (x) => () => (leap(), jump(atOf(x)));
  const of = (tab) => [...marks.values()].filter((h) => !!(h.note && h.note.trim()) === (tab === "note"));
  for (const b of $("side").querySelectorAll("nav button")) {
    const { tab } = b.dataset;
    const n = tab === "bookmark" ? bms.length : of(tab).length;
    b.textContent = NAMES[tab] + (n ? " " + n : "");
  }
  // 照顏色篩：超過一色才出現；那一色都刪光了就回到全部
  const items = sideTab === "bookmark" ? [] : of(sideTab).sort(byPlace);
  const colors = Object.keys(COLORS).filter((c) => items.some((h) => h.color === c));
  if (!colors.includes(sideColor)) sideColor = null;
  $("sidecolors").hidden = colors.length < 2;
  $("sidecolors").replaceChildren(
    ...[null, ...colors].map((c) => {
      const b = document.createElement("button");
      b.setAttribute("aria-pressed", String(c === sideColor));
      if (c) {
        const dot = document.createElement("span");
        dot.style.background = COLORS[c];
        b.append(dot, String(items.filter((h) => h.color === c).length));
        b.title = "只看" + COLOR_NAMES[c] + "色的";
        b.setAttribute("aria-label", b.title);
      } else b.append("全部");
      b.onclick = () => {
        sideColor = c;
        drawSide();
      };
      return b;
    }),
  );
  if (sideTab === "bookmark") {
    for (const b of [...bms].sort(byPlace)) {
      if (!sideMatches(b, query)) continue;
      const li = row(null, b.label, "", "", go(b));
      const rm = document.createElement("button");
      rm.className = "rm";
      rm.append(icon("x"));
      rm.title = "拿掉這個書籤";
      rm.setAttribute("aria-label", "拿掉書籤：" + b.label);
      rm.disabled = bmBusy;
      rm.onclick = () => {
        if (bmBusy) return;
        bmBusy = true;
        showBm();
        send({ kind: "unbookmark", ...atOf(b) });
      };
      li.append(rm);
      list.append(li);
    }
  } else {
    const want = sideTab === "note";
    for (const h of items) {
      if ((sideColor && h.color !== sideColor) || !sideMatches(h, query)) continue;
      const where = [h.page && "第 " + h.page + " 頁", dayOf(h.at)].filter(Boolean).join("・");
      const li = row(COLORS[h.color], h.quote || h.text || "", want ? h.note : "", where, go(h));
      if (canEdit(h)) {
        li.append(tool("pencil", "改顏色或筆記", () => {
          editing = editing === h.id ? null : h.id;
          drawSide();
        }));
        li.append(tool("trash", "刪掉這筆劃線（再按一次確定）", (b) => {
          if (b.dataset.sure) return delNote(h);
          b.dataset.sure = "1";
          b.textContent = "刪？";
          setTimeout(() => b.isConnected && drawSide(), 3000);
        }));
      }
      list.append(li);
      if (editing === h.id) list.append(editBox(h));
    }
  }
  if (!list.childElementCount) {
    const li = document.createElement("li");
    li.className = "empty";
    li.textContent = query ? "這個分頁沒有符合的項目" : { highlight: "這本還沒有劃線", note: "這本還沒有筆記", bookmark: "這本還沒有書籤（按書籤鈕或 B 加）" }[sideTab];
    list.append(li);
  }
  // 搜尋會重畫整列，編輯時保留尚未存的字。
  $("sideq").disabled = !!list.querySelector("textarea");
  tellTyping();
}

// ---- 改刪劃線（#533，照網頁版 TextSelectionPopover 的改色、筆記、刪除）：先改畫面再送，Rust 存好畫上後端那筆，沒存到畫回原本的 ----
let editing = null; // 側欄正在改的那筆 id
// 後端給了 id 的才改得了、刪得了（剛劃、還沒存好的沒有）
const canEdit = (h) => Number.isSafeInteger(h.id) && !!window.ipc;
function editNote(h, color, note) {
  const msg = { kind: "edithighlight", id: h.id };
  if (color !== h.color) msg.color = color;
  if (note !== (h.note || "")) msg.note = note;
  if (Object.keys(msg).length > 2) {
    send(msg);
    Object.assign(h, { color, note });
    repaint();
  }
  drawSide();
}
function icon(name) {
  const ns = "http://www.w3.org/2000/svg";
  const s = document.createElementNS(ns, "svg");
  s.setAttribute("class", "i");
  s.append(document.createElementNS(ns, "use"));
  s.firstChild.setAttribute("href", "#i-" + name);
  return s;
}
function tool(name, title, onClick) {
  const b = document.createElement("button");
  b.className = "rm";
  b.append(icon(name));
  b.title = title;
  b.setAttribute("aria-label", title);
  b.onclick = () => onClick(b);
  return b;
}
function delNote(h) {
  send({ kind: "unhighlight", id: h.id });
  for (const [k, v] of marks) if (v.id === h.id) marks.delete(k);
  if (editing === h.id) editing = null;
  repaint();
  drawSide();
}
function editBox(h) {
  const li = document.createElement("li");
  li.className = "edit";
  let color = h.color;
  const sws = Object.keys(COLORS).map((c) => {
    const b = document.createElement("button");
    b.className = "sw";
    b.style.background = COLORS[c];
    b.title = COLOR_NAMES[c];
    b.setAttribute("aria-label", b.title);
    b.setAttribute("aria-pressed", String(c === color));
    b.onclick = () => {
      color = c;
      for (const x of sws) x.setAttribute("aria-pressed", String(x === b));
    };
    return b;
  });
  const ta = document.createElement("textarea");
  ta.rows = 3;
  ta.placeholder = "筆記（留空就是只劃線）";
  ta.value = ta.defaultValue = h.note || "";
  const ok = document.createElement("button");
  ok.textContent = "存";
  const no = document.createElement("button");
  no.textContent = "取消";
  no.onclick = () => {
    editing = null;
    drawSide();
  };
  ok.onclick = () => {
    editing = null;
    editNote(h, color, clip(ta.value.trim(), MAX_TEXT));
  };
  ta.onkeydown = (e) => {
    if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) ok.onclick();
    if (e.key === "Escape") no.onclick();
    e.stopPropagation();
  };
  const row1 = document.createElement("div");
  row1.className = "sws";
  row1.append(...sws);
  const row2 = document.createElement("div");
  row2.className = "btns";
  row2.append(no, ok);
  li.append(row1, ta, row2);
  setTimeout(() => ta.focus(), 0);
  return li;
}

// ---- 目錄、書內搜尋、縮放、底色（#533，照網頁版 ReaderTopBar） ----
// 縮放和底色記在這台（localStorage；拿不到就只在這次有效）
const store = {
  get: (k) => {
    try {
      return localStorage.getItem("nook." + k);
    } catch {
      return null;
    }
  },
  set: (k, v) => {
    try {
      localStorage.setItem("nook." + k, v);
    } catch {}
  },
};

// 底色：跟 App 的主題（預設）→ 淺色 → 深色 → 護眼。onTheme 由打開的書換成真的（EPUB 要改書頁字色）
const THEMES = { app: "跟 App", light: "淺色", dark: "深色", sepia: "護眼" };
let onTheme = () => {};
const html = document.documentElement;
const theme = () => html.dataset.theme || "app";
// Rust 叫 window.nook.look({dark, bg, panel, fg, muted, line, accent, bad})：App 主題的顏色，選「跟 App」時用
const LOOK = ["bg", "panel", "fg", "muted", "line", "accent", "bad"];
let appLook = null;
function look(o) {
  if (!o || typeof o !== "object" || !LOOK.every((k) => /^#[0-9a-f]{6}$/.test(o[k]))) return;
  appLook = o;
  showTheme();
}
function setTheme(t) {
  if (!Object.hasOwn(THEMES, t)) return;
  if (t === "app") delete html.dataset.theme;
  else html.dataset.theme = t;
  store.set("theme", t);
  showTheme();
}
function showTheme() {
  const o = theme() === "app" ? appLook : null;
  for (const k of LOOK) {
    if (o) html.style.setProperty("--" + k, o[k]);
    else html.style.removeProperty("--" + k);
  }
  html.style.colorScheme = o ? (o.dark ? "dark" : "light") : "";
  $("theme").textContent = THEMES[theme()];
  onTheme();
}
if (Object.hasOwn(THEMES, store.get("theme") || "") && store.get("theme") !== "app") html.dataset.theme = store.get("theme");
matchMedia("(prefers-color-scheme: dark)").addEventListener("change", showTheme);
$("theme").onclick = () => {
  const ts = Object.keys(THEMES);
  setTheme(ts[(ts.indexOf(theme()) + 1) % ts.length]);
};
showTheme();

// 縮放：PDF 是頁面放大倍數、EPUB 是字級，都用 %（範圍跟網頁版 useReaderZoom 差不多）
const ZOOM = kind === "epub" ? { min: 80, max: 150, step: 10 } : { min: 60, max: 240, step: 20 };
let zoom = Number(store.get("zoom." + kind));
if (!(zoom >= ZOOM.min && zoom <= ZOOM.max)) zoom = 100;
let onZoom = () => {};
function showZoom() {
  $("zoom").textContent = zoom + "%";
  $("zout").disabled = zoom <= ZOOM.min;
  $("zin").disabled = zoom >= ZOOM.max;
}
function setZoom(z) {
  z = Math.max(ZOOM.min, Math.min(ZOOM.max, z));
  if (z === zoom) return;
  zoom = z;
  store.set("zoom." + kind, String(z));
  showZoom();
  onZoom();
}
$("zin").onclick = () => setZoom(zoom + ZOOM.step);
$("zout").onclick = () => setZoom(zoom - ZOOM.step);
showZoom();

// 翻頁：一次一頁；捲動：整本接成一長條，滑鼠滾動一路往下看（同網頁版 viewMode）。onFlow 由打開的書換成真的
let scrolled = store.get("flow") === "scroll";
let onFlow = () => {};
// 捲動時捲的是哪個框
const scroller = () => (kind === "epub" ? $("epub").querySelector(".epub-container") : $("pdf"));
function showFlow() {
  $("flow").textContent = scrolled ? "捲動" : "翻頁";
  $("flow").title = scrolled ? "現在是連續捲動；按了換成一次一頁" : "現在是一次一頁；按了換成連續捲動，滑鼠滾動一路往下看";
}
$("flow").onclick = () => {
  scrolled = !scrolled;
  store.set("flow", scrolled ? "scroll" : "page");
  $("flow").blur(); // 接著按空白鍵是往下捲，不是再按一次
  setAuto(0);
  showFlow();
  onFlow();
};
showFlow();
// ↑↓、空白鍵、PageUp/Down。捲動時焦點不在書上瀏覽器不會自己捲，這裡捲；一次一頁時翻頁（放大的 PDF 先捲完這一頁）
function scrollKey(e) {
  const c = scroller();
  const back = e.key === "ArrowUp" || e.key === "PageUp" || (e.key === " " && e.shiftKey);
  if (!c || !(back || ["ArrowDown", "PageDown", " "].includes(e.key))) return;
  e.preventDefault();
  const sign = back ? -1 : 1;
  const more = back ? c.scrollTop > 1 : c.scrollTop + c.clientHeight < c.scrollHeight - 1;
  if (!scrolled && (kind === "epub" || !more)) return turn(sign);
  c.scrollBy(0, sign * (e.key.startsWith("Arrow") ? 60 : c.clientHeight * 0.9));
}

// ---- 整本讀到幾 %：最下面那條。seekTo(0–100) 由打開的書換成真的 ----
let seekTo = () => {};
function showPct(v, drag) {
  const s = $("seek");
  if (!drag) s.value = v;
  s.disabled = false;
  s.style.setProperty("--p", v + "%");
  $("pct").textContent = Math.floor(v) + "%";
  s.setAttribute("aria-valuetext", Math.floor(v) + "%");
  autoLeft = autoSec; // 翻了頁就重新倒數
}
$("seek").oninput = () => showPct(Number($("seek").value), true);
$("seek").onchange = () => (leap(), seekTo(Number($("seek").value)));
$("seek").onpointerup = () => setTimeout(() => $("seek").blur(), 0); // 接著按 ←→ 是翻頁

// ---- ⋯ 選單：全螢幕、匯出筆記、自動翻頁；窄的時候放不下的工具也收進來 ----
function openMenu(on) {
  $("menu").hidden = !on;
  $("more").setAttribute("aria-expanded", String(on));
}
$("more").onclick = () => openMenu($("menu").hidden);
window.addEventListener("blur", () => openMenu(false)); // 點進書頁（iframe）時主頁收不到那一下
const fullscreen = () => send({ kind: "fullscreen" });
$("full").onclick = () => (openMenu(false), fullscreen());
$("export").onclick = () => (openMenu(false), send({ kind: "export" }));
const narrow = matchMedia("(max-width: 760px)");
function fit() {
  for (const id of ["zout", "zoom", "zin", "flow", "theme"]) {
    if (narrow.matches) $("tools").append($(id));
    else $("title").before($(id));
  }
}
narrow.addEventListener("change", fit);
fit();

// 自動翻頁（同網頁版：5–60 秒，只在一次一頁時）：工具列、選單開著或 App 在背景時停著不數，到最後一頁就停
let autoSec = 0;
let autoLeft = 0;
let autoTimer = 0;
function setAuto(sec) {
  autoSec = autoLeft = sec;
  clearInterval(autoTimer);
  if (sec) autoTimer = setInterval(autoTick, 1000);
  showAuto();
}
function showAuto() {
  $("auto").hidden = !autoSec;
  $("auto").textContent = "停 " + autoLeft;
  $("autoline").hidden = scrolled;
  for (const b of $("autoline").querySelectorAll("button")) b.setAttribute("aria-pressed", String(Number(b.dataset.sec) === autoSec));
}
function autoTick() {
  if (document.hidden || ["hlbar", "lkcard", "menu"].some((i) => !$(i).hidden)) return;
  if (--autoLeft <= 0) {
    if ($("next").disabled) return setAuto(0), status("已經到最後一頁，自動翻頁停了");
    autoLeft = autoSec;
    turn(1);
  }
  showAuto();
}
$("auto").onclick = () => setAuto(0);
for (const sec of [5, 10, 15, 30, 60]) {
  const b = document.createElement("button");
  b.dataset.sec = sec;
  b.textContent = sec + " 秒";
  b.onclick = () => (openMenu(false), setAuto(sec === autoSec ? 0 : sec));
  $("autoline").append(b);
}
showAuto();

// 左邊的目錄和搜尋，同時只開一個；name 是 null 就都收起
let onLayout = () => {}; // 書的框變了大小，打開的書重排
const WIDE = 900;
function openLeft(name, on = true) {
  for (const n of ["toc", "find"]) {
    const show = n === name && on;
    $(n + "side").hidden = !show;
    $(n).setAttribute("aria-expanded", String(show));
  }
  // 搜尋收起來時，上一個／下一個搬到最下面
  if ($("findside").hidden) $("foot").prepend($("findnav"));
  else $("findrow").append($("findnav"));
  const push = !!name && on && innerWidth >= WIDE;
  if (push !== document.querySelector("main").classList.contains("pushed")) {
    document.querySelector("main").classList.toggle("pushed", push);
    onLayout();
  }
  if (name === "toc" && on) drawToc();
  if (name === "find" && on) $("findq").focus(), $("findq").select();
}
$("toc").onclick = () => openLeft("toc", $("tocside").hidden);
$("find").onclick = () => openLeft("find", $("findside").hidden);
// 左邊那欄現在多寬；沒開是 0
const leftW = () => $("tocside").offsetWidth || $("findside").offsetWidth;
// 欄邊的線：拖著改寬、記在這台，點兩下回預設。dir 是往右拖變寬（1）還是變窄（-1）；
// 最多佔四成，兩邊都開、都拖到底，中間還看得到書
function grip(side, name, dir) {
  const set = (w) => html.style.setProperty("--" + name, `clamp(200px, ${w}px, 40vw)`);
  const saved = Number(store.get(name));
  if (saved > 0) set(saved);
  const g = document.createElement("div");
  g.className = "grip";
  g.title = "拖著調整，點兩下回自動";
  let from = null;
  g.onpointerdown = (e) => {
    if (e.button) return;
    e.preventDefault();
    from = { x: e.clientX, w: side.offsetWidth, now: 0 };
    g.setPointerCapture(e.pointerId);
    g.classList.add("on");
  };
  g.onpointermove = (e) => {
    if (!from || e.clientX === from.x) return;
    from.now = Math.round(from.w + dir * (e.clientX - from.x));
    set(from.now);
  };
  g.onpointerup = g.onpointercancel = () => {
    if (from?.now) store.set(name, String(side.offsetWidth)), onLayout();
    from = null;
    g.classList.remove("on");
  };
  g.ondblclick = () => {
    store.set(name, "");
    html.style.removeProperty("--" + name);
    onLayout();
  };
  side.append(g);
}
grip($("tocside"), "leftw", 1);
grip($("findside"), "leftw", 1);
grip($("side"), "sidew", -1);
// 窄的時候面板蓋住書，點了一項就收起來
const closeIfNarrow = (name) => innerWidth < WIDE && openLeft(name, false);

// 目錄：[{label, level, page|href}]，由打開的書填。tocAt 回現在讀到哪一項，tocGo 跳過去
let toc = null;
let tocAt = () => -1;
let tocGo = () => {};
// 哪幾頁（PDF）／哪幾章（EPUB：1 看過開頭、2 看到最後）看過，記在這台。目錄那一項的 spot 是從第幾頁／第幾章開始，spotEnd 是全書最後一個
const READ_KEY = "read." + q.get("book");
const seenAt = (() => {
  try {
    return new Map(Object.entries(JSON.parse(store.get(READ_KEY)) || {}).map(([k, v]) => [Number(k), v]));
  } catch {
    return new Map();
  }
})();
let spotEnd = 0;
function sawSpot(i, full) {
  const v = full ? 2 : 1;
  if ((seenAt.get(i) || 0) >= v) return;
  seenAt.set(i, v);
  store.set(READ_KEY, JSON.stringify(Object.fromEntries(seenAt)));
}
// 目錄一項（到下一個同級或更上級的項目之前）：都讀過 2、讀了一部分 1、還沒 0
function readState(i) {
  const { spot: from, level } = toc[i];
  if (!(from >= 0)) return 0;
  // shortcut: EPUB 只記到檔，好幾項在同一個檔時分不出讀到哪一項，只標第一項
  if (kind === "epub" && toc.findIndex((t) => t.spot === from) !== i) return 0;
  const next = toc.find((t, k) => k > i && t.level <= level && t.spot > from);
  const to = next ? next.spot - 1 : spotEnd;
  let full = true;
  let some = false;
  for (let k = from; k <= to; k++) {
    full = full && seenAt.get(k) === 2;
    some = some || seenAt.has(k);
  }
  return full ? 2 : some ? 1 : 0;
}
function drawToc() {
  if ($("tocside").hidden) return;
  const list = $("toclist");
  list.replaceChildren();
  const cur = tocAt();
  (toc || []).forEach((t, i) => {
    const li = document.createElement("li");
    li.tabIndex = 0;
    li.style.paddingLeft = 10 + Math.min(t.level, 6) * 14 + "px";
    if (t.page) {
      const w = document.createElement("span");
      w.className = "where";
      w.textContent = t.page;
      li.append(w);
    }
    const got = readState(i);
    const seen = document.createElement("span");
    seen.className = got === 2 ? "seen done" : "seen";
    if (got) {
      seen.textContent = got === 2 ? "✓" : "◐";
      seen.title = got === 2 ? "讀過了" : "讀了一部分";
      seen.role = "img";
      seen.setAttribute("aria-label", seen.title);
    }
    li.append(seen, t.label);
    if (i === cur) li.className = "cur";
    const go = () => (leap(), tocGo(t), closeIfNarrow("toc"));
    li.onclick = go;
    li.onkeydown = (e) => e.key === "Enter" && go();
    list.append(li);
  });
  if (!list.childElementCount) {
    const li = document.createElement("li");
    li.className = "empty";
    li.textContent = toc ? "這本沒有目錄" : "讀目錄中…";
    list.append(li);
  }
  const c = list.querySelector(".cur");
  if (c) c.scrollIntoView({ block: "nearest" });
}

// 書內搜尋：不分全半形、大小寫、空白（跟網頁版 pdfFind.squash 一樣）。
// findIn 回 text 裡每一處的 {before, hit, after}；hit 是原文那段，拿去文字層找得到
// 有的 PDF 每個字中間夾一個看不見的 U+0000（書 3403 每一頁都是），當空白一樣不比
const GAP = /[\s\0]+/g;
const squash = (s) => s.normalize("NFKC").toLowerCase().replace(GAP, "");
function findIn(text, query, max) {
  const want = squash(query);
  if (!want) return [];
  let flat = "";
  const owner = []; // flat 每個字來自 text 的哪個位置
  const ends = []; // 那個字在 text 的結尾
  // 字連同後面的組合符號一起比：有的 PDF 把 é 拆成 e 加一個重音
  for (const ch of text.matchAll(/\P{M}\p{M}*|\p{M}/gu)) {
    const t = squash(ch[0]);
    for (let k = 0; k < t.length; k++) owner.push(ch.index), ends.push(ch.index + ch[0].length);
    flat += t;
  }
  const out = [];
  for (let at = flat.indexOf(want); at >= 0 && out.length < max; at = flat.indexOf(want, at + want.length)) {
    const s = owner[at];
    const e = ends[at + want.length - 1];
    out.push({
      before: Array.from(text.slice(Math.max(0, s - 60), s)).slice(-30).join(""),
      hit: text.slice(s, e),
      after: Array.from(text.slice(e, e + 60)).slice(0, 30).join(""),
    });
  }
  return out;
}

// searchBook(query, add, progress) 由打開的書換成真的：每找到一處叫 add({before, hit, after, page|cfi, where})，
// add 回 false 就停（換了新搜尋或太多）。findGo 跳到那一處並標出來，clearFind 拿掉標記
const MAX_HITS = 300;
let searchBook = async () => {};
let findGo = () => {};
let clearFind = () => {};
let findRun = 0;
let hits = []; // 這次找到的 [{h, li}]
let hitAt = -1;
let found = ""; // 這次找的字
// 同一個字再按 Enter 是下一個、Shift+Enter 上一個
function onFind(back) {
  if (hits.length && $("findq").value === found) return goHit(hitAt + (back ? -1 : 1));
  found = $("findq").value;
  runFind(found);
}
$("findform").onsubmit = (e) => {
  e.preventDefault();
  onFind(false);
};
$("findq").onkeydown = (e) => {
  if (e.key !== "Enter" || !e.shiftKey || e.isComposing || e.keyCode === 229) return;
  e.preventDefault();
  onFind(true);
};
function goHit(i) {
  if (!hits.length) return;
  hitAt = (Math.max(i, -1) + hits.length) % hits.length;
  hits.forEach((x, k) => x.li.classList.toggle("cur", k === hitAt));
  hits[hitAt].li.scrollIntoView({ block: "nearest" });
  leap();
  findGo(hits[hitAt].h);
  showHits();
}
function showHits() {
  $("findnav").hidden = !hits.length;
  $("findpos").textContent = (hitAt < 0 ? "–" : hitAt + 1) + " / " + hits.length;
}
$("fprev").onclick = () => goHit(hitAt - 1);
$("fnext").onclick = () => goHit(hitAt + 1);
$("findoff").onclick = () => runFind("");
async function runFind(query) {
  const run = ++findRun;
  const list = $("findlist");
  list.replaceChildren();
  hits = [];
  hitAt = -1;
  showHits();
  clearFind();
  query = clip(query.trim(), 200);
  if (!squash(query)) return ($("findinfo").textContent = "");
  let n = 0;
  const add = (h) => {
    if (run !== findRun || n >= MAX_HITS) return false;
    n++;
    const li = hitRow(h);
    hits.push({ h, li });
    list.append(li);
    showHits();
    return n < MAX_HITS;
  };
  $("findinfo").textContent = "找中…";
  try {
    await searchBook(query, add, (msg) => run === findRun && ($("findinfo").textContent = msg));
  } catch (e) {
    console.warn("搜尋中斷：", e);
  }
  if (run !== findRun) return;
  $("findinfo").textContent = !n ? "沒找到" : n >= MAX_HITS ? "超過 " + MAX_HITS + " 處，只列前面的" : "找到 " + n + " 處";
}
function hitRow(h) {
  const li = document.createElement("li");
  li.tabIndex = 0;
  if (h.where) {
    const w = document.createElement("span");
    w.className = "where";
    w.textContent = h.where;
    li.append(w);
  }
  const m = document.createElement("mark");
  m.textContent = h.hit;
  li.append("…" + h.before, m, h.after + "…");
  const go = () => {
    goHit(hits.findIndex((x) => x.li === li));
    closeIfNarrow("find");
  };
  li.onclick = go;
  li.onkeydown = (e) => e.key === "Enter" && go();
  return li;
}

// ---- 頁邊標記：這本書已整理進 wiki 的原句（#311 行動 118） ----
// Rust 叫 window.nook.links([{q, page, refs:[{page:slug,title,claim}]}])：PDF 一頁一頁給（page 有值），
// EPUB 一次給全本（page 是 null，在畫出來的章節裡用原句找）。外面來的：型別、長度都檢查，不合的略過
const wiki = new Map();
let relink = () => {};
const okSlug = (s) => typeof s === "string" && s.length > 0 && s.length <= 200 && !/[\u0000-\u001f\u007f]/.test(s);
function links(list) {
  if (!Array.isArray(list)) return;
  for (const l of list.slice(0, 5000)) {
    if (!l || typeof l.q !== "string" || !l.q.trim() || !Array.isArray(l.refs)) continue;
    const page = Number.isSafeInteger(l.page) && l.page >= 1 ? l.page : null;
    const refs = l.refs
      .slice(0, 20)
      .filter((r) => r && okSlug(r.page) && typeof r.title === "string" && typeof r.claim === "string")
      .map((r) => ({ slug: r.page, title: clip(r.title, 200), claim: clip(r.claim, 1000) }));
    if (refs.length) wiki.set(page + "\n" + l.q, { q: clip(l.q, MAX_TEXT), page, refs });
  }
  relink();
}

// found 是 [{link, top}]（主頁座標），記號排在 x 那一直行；同一行好幾句往下錯開
function placeMarks(found, x) {
  const lk = $("lk");
  lk.replaceChildren();
  const m = document.querySelector("main").getBoundingClientRect();
  let last = -Infinity;
  for (const { link, top } of found.sort((a, b) => a.top - b.top)) {
    const y = Math.max(top - m.top, last + 16);
    last = y;
    const b = document.createElement("button");
    b.className = "mk";
    b.title = link.refs.map((r) => r.title).join("、");
    b.setAttribute("aria-label", "Wiki：" + b.title);
    Object.assign(b.style, { left: x - m.left + "px", top: y + "px" });
    b.onclick = (e) => {
      e.stopPropagation();
      showCard(link, b);
    };
    lk.append(b);
  }
}

// 小卡：每條 wiki 主張；點標題請 App 開那頁 Wiki
function showCard(link, mark) {
  const c = $("lkcard");
  c.replaceChildren();
  for (const r of link.refs) {
    const t = document.createElement("button");
    t.textContent = r.title;
    t.title = "開這頁 Wiki";
    t.onclick = () => {
      send({ kind: "wiki", slug: r.slug });
      hideCard();
    };
    const p = document.createElement("p");
    p.textContent = r.claim;
    c.append(t, p);
  }
  c.hidden = false;
  const m = document.querySelector("main").getBoundingClientRect();
  const b = mark.getBoundingClientRect();
  c.style.top = Math.max(4, Math.min(b.top - m.top, m.height - c.offsetHeight - 4)) + "px";
  c.style.left = Math.max(4, b.left - m.left - c.offsetWidth - 8) + "px";
}
function hideCard() {
  $("lkcard").hidden = true;
}

// 選字後的工具列。pick 是選的那段：{ text, raw, at: {page}|{cfi}, clear() }（raw 沒截短，複製用）；rect 是選取範圍在主頁的位置。
// 點書上的劃線也用它：pick 是 { edit: 那筆, raw, clear() }，換色、寫筆記都是改那筆
let pick = null;
let pickRect = null;
function showBar(p, rect) {
  pick = p;
  pickRect = rect;
  const h = p.edit;
  for (const b of document.querySelectorAll("#hlbar [data-color]")) {
    if (h) b.setAttribute("aria-pressed", String(b.dataset.color === h.color));
    else b.removeAttribute("aria-pressed");
  }
  $("hldel").hidden = !h;
  $("hldel").textContent = "刪";
  $("hldel").title = "刪掉這筆劃線（再按一次確定）";
  $("hlnote").title = h ? "改這筆的筆記" : "劃線並寫筆記";
  $("hltext").placeholder = h ? "筆記（留空就是只劃線；Enter 存，Shift+Enter 換行）" : "筆記（Enter 存成黃色、點顏色存成那色；Shift+Enter 換行）";
  $("hltext").value = (h && h.note) || "";
  $("hlform").hidden = !$("hltext").value; // 有筆記的點開就看得到
  $("hlbar").hidden = false;
  placeBar();
  tellTyping();
}
function placeBar() {
  const bar = $("hlbar");
  const m = document.querySelector("main").getBoundingClientRect();
  // 手機選字，兩端的把手垂在字下面：讓開，才不會蓋住顏色那幾顆
  let top = pickRect.bottom - m.top + (pick.edit || !matchMedia("(hover: none)").matches ? 8 : 36);
  if (top + bar.offsetHeight > m.height) top = pickRect.top - m.top - bar.offsetHeight - 8;
  // 手機鍵盤出來畫面變矮，選的那段可能已經在鍵盤下面：工具列照樣留在看得到的地方
  bar.style.top = Math.max(4, Math.min(top, m.height - bar.offsetHeight - 4)) + "px";
  bar.style.left = Math.max(4, Math.min(pickRect.left - m.left, m.width - bar.offsetWidth - 4)) + "px";
}
function hideBar() {
  pick = null;
  $("hlbar").hidden = true;
  tellTyping();
}
// 筆記框有打了還沒存的字：跟 App 說一聲（只說有沒有），電腦版這時不自己重開成新版。變了才送
let typing = false;
function tellTyping() {
  const bar = pick && !$("hlform").hidden && $("hltext").value.trim() !== ((pick.edit && pick.edit.note) || "");
  const box = document.querySelector("li.edit textarea");
  const now = !!bar || (!!box && box.value !== box.defaultValue);
  if (now !== typing) send({ kind: "typing", on: (typing = now) });
}
document.addEventListener("input", tellTyping);
// 畫面自己動了（換大小、重排）：正在寫筆記就留著，手機一叫出鍵盤書頁就會變矮
function moveBar() {
  if (pick && document.activeElement === $("hltext")) placeBar();
  else hideBar();
}
// 送出，並先在畫面上標起來（樂觀顯示）
function save(color) {
  if (!pick || !isColor(color)) return;
  const note = $("hlform").hidden ? "" : clip($("hltext").value.trim(), MAX_TEXT);
  if (pick.edit) {
    editNote(pick.edit, color, note);
    return hideBar();
  }
  const msg = { kind: "highlight", color, text: pick.text, ...pick.at };
  if (note) msg.note = note;
  send(msg);
  addMark({ color, text: pick.text, quote: pick.text, note, ...pick.at });
  pick.clear();
  hideBar();
  repaint();
}
// 按鈕不搶走選取範圍和筆記框的焦點
$("hlbar").addEventListener("mousedown", (e) => {
  if (e.target.closest("button")) e.preventDefault();
});
$("hlbar").addEventListener("click", (e) => {
  const b = e.target.closest("button");
  if (!b) return;
  if (b.dataset.color) save(b.dataset.color);
  else if (b.id === "hlsave") saveNote();
  else if (b.id === "hlcopy") copy(pick.raw);
  else if (b.id === "hlquote") copy(quoted(pick), "已複製成引用");
  else if (b.id === "hlask") {
    const text = clip(pick.raw.trim(), MAX_TEXT);
    if (text) send({ kind: "explain", text });
    pick.clear();
    hideBar();
  }
  else if (b.id === "hldel") {
    if (b.textContent === "刪") return (b.textContent = "再按一次刪掉");
    delNote(pick.edit);
    hideBar();
  }
  else if (b.id === "hlnote") {
    $("hlform").hidden = false;
    placeBar();
    $("hltext").focus();
  }
});
$("hltext").addEventListener("keydown", (e) => {
  // 中文輸入法選字時的 Enter 不算
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing && e.keyCode !== 229) {
    e.preventDefault();
    saveNote();
  }
});
const saveNote = () => save(pick && pick.edit ? pick.edit.color : "yellow");
// 引用的 Markdown，格式同網頁的 QuoteCard；PDF 寫頁碼，EPUB 沒有頁碼就寫現在這章
function quoted({ raw, at, edit }) {
  const title = clip(q.get("title") || "", 300);
  const { page } = at || edit;
  const chap = kind === "epub" && (toc || [])[tocAt()];
  const where = page ? "p." + page : chap ? chap.label : "";
  const lines = raw.trim().split("\n").map((l) => "> " + l);
  if (title) lines.unshift("> **" + title + "**", ">");
  if (where) lines.push("> — " + where);
  return lines.join("\n");
}
// nook:// 的頁面沒有 navigator.clipboard，用舊的做法；唯讀的框不會叫出手機鍵盤
function copy(text, done = "已複製") {
  const t = document.createElement("textarea");
  t.value = text;
  t.readOnly = true;
  t.style.cssText = "position: fixed; top: 0; opacity: 0";
  document.body.append(t);
  t.select();
  const ok = document.execCommand("copy");
  t.remove();
  pick.clear();
  hideBar();
  status(ok ? done : "複製不了，請用系統的複製", !ok);
}
document.addEventListener("mousedown", (e) => {
  if (!(e.target.closest && e.target.closest("#hlbar"))) hideBar();
  if (!(e.target.closest && e.target.closest("#lkcard, .mk"))) hideCard();
  if (!(e.target.closest && e.target.closest("#menu, #more"))) openMenu(false);
});

// ---- 點、滑書頁：點劃線開工具列改它；一次一頁時點左右各 25%、左右滑是翻頁 ----
// picked 回現在有沒有選字，hitMark(x, y) 回點到的那筆 {h, rect}，都由打開的書換成真的。座標都是主頁的
let picked = () => !window.getSelection().isCollapsed;
let hitMark = () => null;
let press = null; // 手指、滑鼠按下去的地方
function down(x, y, touch, target) {
  stay();
  const c = scroller();
  if (!c || target.closest("aside, #hlbar, #lkcard, #menu, .mk")) return (press = null);
  press = {
    x,
    y,
    touch,
    when: Date.now(),
    // 那一下是用來收起選取、工具列、小卡的，就不翻頁
    free: ["hlbar", "lkcard", "menu"].every((i) => $(i).hidden) && !picked(),
    // 放大的 PDF 那一邊還能捲，滑是捲
    left: kind === "pdf" && c.scrollLeft > 1,
    right: kind === "pdf" && c.scrollLeft + c.clientWidth < c.scrollWidth - 1,
  };
}
function swipe(x, y) {
  const p = press;
  if (scrolled || !p || !p.free || Date.now() - p.when > 600 || picked()) return;
  const dx = x - p.x;
  if (Math.abs(dx) < 50 || Math.abs(dx) < 1.5 * Math.abs(y - p.y) || (dx < 0 ? p.right : p.left)) return;
  press = null;
  turn(dx < 0 ? 1 : -1);
}
function tap(x, y, target) {
  const p = press;
  press = null;
  if (!p || picked()) return;
  // 手指點的 click，Chromium 會把座標挪到旁邊的東西上：用按下去的位置（手指移動過就沒有 click）
  if (p.touch) ({ x, y } = p);
  else if (Math.hypot(x - p.x, y - p.y) > 5) return;
  if (target.closest("a, button, input, textarea, [data-nook-href]")) return;
  const hit = hitMark(x, y);
  if (hit) return openMark(hit);
  if (scrolled || !p.free) return;
  const m = document.querySelector("main");
  const box = m.getBoundingClientRect();
  const left = box.left + (m.classList.contains("pushed") ? leftW() : 0);
  const at = (x - left) / (($("side").hidden ? box.right : $("side").getBoundingClientRect().left) - left);
  const d = at < 0.25 ? -1 : at > 0.75 ? 1 : 0;
  if (!d) return;
  // 滑鼠點在字上可能是雙擊選字的第一下，等一下再翻
  const word = !p.touch && (target.ownerDocument !== document || target.closest(".textLayer span"));
  if (!word) return turn(d);
  setTimeout(() => !press && !picked() && $("hlbar").hidden && turn(d), 250);
}
function openMark({ h, rect }) {
  if (canEdit(h)) showBar({ edit: h, raw: h.quote || h.text || "", clear() {} }, rect);
}
const within = (r, x, y) => x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
{
  const m = document.querySelector("main");
  m.addEventListener("pointerdown", (e) => e.button === 0 && down(e.clientX, e.clientY, e.pointerType === "touch", e.target), true);
  m.addEventListener("touchstart", (e) => e.touches.length > 1 && (press = null), { passive: true });
  m.addEventListener("touchend", (e) => swipe(e.changedTouches[0].clientX, e.changedTouches[0].clientY));
  m.addEventListener("click", (e) => tap(e.clientX, e.clientY, e.target));
}

// ---- 打開時跳到一句原文：網址的 &quote=（外面來的，只拿來比對文字）。findQuote 由打開的書換成真的：
// 先找 page／cfi 那一處再找整本，回 findGo 要的那種 h，沒有就 null ----
const quote = clip(q.get("quote") || "", 300);
let findQuote = async () => null;
// 自己跳到那句時回報的位置帶 jump：不是使用者翻的，App 不記（沒讀過的書看一眼，不排進「繼續閱讀」）
let jumping = false;
const sendPlace = (at) => send({ kind: "progress", ...at, ...(jumping && { jump: true }) });
const looking = "找那句原文中…";
let seeking = false;
function stopQuote() {
  if (seeking && $("status").textContent === looking) status("");
  seeking = jumping = false;
}
async function goQuote() {
  if (!squash(quote)) return;
  const run = findRun;
  seeking = true;
  status(looking);
  const was = turn;
  turn = (d) => (stopQuote(), was(d));
  const h = await findQuote().catch(() => null);
  if (!seeking) return;
  stopQuote();
  if (run !== findRun) return;
  if (!h) return status("書裡找不到那句原文，先停在這裡");
  jumping = true;
  findGo(h);
  // 標記留著（到自己搜尋為止）：讀到一半消失，會以為沒標
  setTimeout(() => (jumping = false), 8000);
}

// 在 root（PDF 文字層、EPUB 章節的 body）裡找那段字，不管空白、換行（選取範圍的字串跟文字層的空白不一定一樣），回 Range 或 null。
// 同一個 root 找好幾句時先 textIndex 一次，再一句一句 rangeOf
function textIndex(root) {
  const at = [];
  let hay = "";
  const w = root.ownerDocument.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  for (let t; (t = w.nextNode()); ) {
    for (let i = 0; i < t.data.length; i++) {
      if (/[\s\0]/.test(t.data[i])) continue;
      hay += t.data[i];
      at.push([t, i]);
    }
  }
  return { hay, at, doc: root.ownerDocument };
}
// nth：同樣的字第幾個（0 起算）
function rangeOf({ hay, at, doc }, text, nth = 0) {
  const want = text.replace(GAP, "");
  if (!want) return null;
  let i = hay.indexOf(want);
  while (i >= 0 && nth-- > 0) i = hay.indexOf(want, i + want.length);
  if (i < 0) return null;
  const r = doc.createRange();
  r.setStart(...at[i]);
  const [end, off] = at[i + want.length - 1];
  r.setEnd(end, off + 1);
  return r;
}

// 選的那段是這頁同樣的字的第幾個（0 起算，數法同 rangeOf）；數不出來當第一個
function nthOf({ hay, at }, text, range) {
  const want = text.replace(GAP, "");
  const start = at.findIndex(([t, i]) => range.comparePoint(t, i) >= 0);
  let n = 0;
  let i = want && start >= 0 ? hay.indexOf(want) : -1;
  for (; i >= 0 && i < start; n++) i = hay.indexOf(want, i + want.length);
  return i >= 0 ? n : 0;
}

// 檔案裡寫的書名常是「Microsoft Word - …」或一串亂碼：App 給了書名（寫在上面那列）就不再放
function fileTitle(t) {
  $("title").textContent = q.get("title") ? "" : t || "";
}

async function main() {
  send({ kind: "ready" });
  const id = q.get("book") || "";
  if (!/^[1-9][0-9]{0,11}$/.test(id) || (kind !== "pdf" && kind !== "epub")) {
    status("沒有指定要開的書");
    return;
  }
  // PDF 分段拿（/book/ 支援 Range），大本書先出第一頁；EPUB 是 zip，要整本
  if (kind === "pdf") return openPdf(await pdfRanges("book/" + id));
  const res = await fetch("book/" + id);
  if (!res.ok) throw new Error("讀不到這本書（" + res.status + "）");
  await openEpub(await res.arrayBuffer());
}

// ---- PDF：畫在主頁（跟 ipc 同一框架），所以不跑 PDF 的 JS、不畫表單、不開外部連結 ----

// pdf.js 自己只對 http(s) 網址用 Range（Mac 是 nook://），所以自己拿、交給 PDFDataRangeTransport；兩個平台同一條路
async function pdfRanges(url) {
  const get = async (begin, end) => {
    const res = await fetch(url, { headers: { Range: `bytes=${begin}-${end - 1}` } });
    if (res.status !== 206) throw new Error("讀不到這本書（" + res.status + "）");
    return res;
  };
  const first = await get(0, 65536);
  const total = Number((first.headers.get("Content-Range") || "").split("/")[1]);
  if (!Number.isSafeInteger(total) || total <= 0) throw new Error("讀不到這本書（長度不對）");
  const t = new pdfjs.PDFDataRangeTransport(total, new Uint8Array(await first.arrayBuffer()));
  t.requestDataRange = (begin, end) =>
    get(begin, end)
      .then((r) => r.arrayBuffer())
      .then((b) => t.onDataRange(begin, new Uint8Array(b)))
      .catch((e) => status(String(e.message || e), true));
  return t;
}

async function openPdf(range) {
  pdfjs.GlobalWorkerOptions.workerSrc = new URL("pdf.worker.mjs", location.href).href;
  const doc = await pdfjs.getDocument({
    range,
    isEvalSupported: false, // 6.x 已經不用 eval 了，留著表示意思；CSP 也沒 unsafe-eval
    enableXfa: false,
    useWasm: false, // CSP 沒有 wasm-unsafe-eval；JPEG2000、JBIG2 的圖畫不出來
    useSystemFonts: true,
    // 沒給 standardFontDataUrl、cMapUrl：不從別處抓字型資料
  }).promise;
  // enableScripting 是 pdf.js viewer 的選項；這裡沒有 viewer，也沒載 pdf.sandbox，PDF 的 JS 沒地方跑
  const meta = await doc.getMetadata().catch(() => null);
  fileTitle(meta && meta.info && meta.info.Title);
  $("pdf").hidden = $("foot").hidden = false;

  let n = 0; // 現在第幾頁
  let findHit = null; // 搜尋點到的那處 {page, text, nth, scroll}
  const stage = $("pdf");
  // 還沒畫過的頁先當跟第一頁一樣大（第一頁壞了就當 Letter）
  const first = await doc.getPage(1).then((x) => x.getViewport({ scale: 1 })).catch(() => ({ width: 612, height: 792 }));

  // 一頁一個框：翻頁只有一個、換頁時重用；捲動整本都有，看得到的前後才畫。
  // idx 是文字層畫好後的字（null 就是還沒畫好），run 加一就是剛才那次畫的不算了
  let boxes = [];
  const div = (cls) => Object.assign(document.createElement("div"), { className: cls });
  function newBox(p) {
    const el = div("page");
    const b = { p, el, base: null, run: 0, idx: null, task: null, near: false };
    b.canvas = document.createElement("canvas");
    b.hl = div("hl");
    b.layer = div("textLayer");
    b.links = div("links");
    el.append(b.canvas, b.hl, b.layer, b.links);
    return b;
  }
  const boxOf = (p) => boxes.find((b) => b.p === p);
  function clear(b) {
    b.run++;
    if (b.task) b.task.cancel();
    b.task = b.idx = null;
    b.canvas.width = b.canvas.height = 0; // 畫過的點陣很大，離開就放掉
    for (const x of [b.hl, b.layer, b.links]) x.replaceChildren();
    b.el.classList.remove("bad");
  }
  // 這一頁畫不出來：在那一頁上寫出來，不留一張空白
  function bad(b, run, e) {
    if (run !== b.run) return;
    console.warn("第 " + b.p + " 頁畫不出來：", e);
    sizeBox(b);
    b.el.classList.add("bad");
  }

  // 100%：翻頁是整頁放得進來；捲動是寬度放得進來，視窗很寬時最多 900
  const scaleOf = (base) => {
    const w = stage.clientWidth - 32;
    return (zoom / 100) * (scrolled ? Math.min(w, 900) / base.width : Math.min(w / base.width, (stage.clientHeight - 32) / base.height));
  };
  function sizeBox(b) {
    const vp = b.base || first;
    const scale = scaleOf(vp);
    b.el.style.width = Math.floor(vp.width * scale) + "px";
    b.el.style.height = Math.floor(vp.height * scale) + "px";
  }

  async function draw(b) {
    clear(b);
    const run = b.run;
    const page = await doc.getPage(b.p).catch((e) => bad(b, run, e));
    if (!page || run !== b.run) return;
    b.base = page.getViewport({ scale: 1 });
    // 捲動時上面的頁變高變矮，把捲到的位置補回來，看到的才不會跳（WebKit 自己不補）
    const was = b.el.offsetHeight;
    const above = scrolled && b.el.offsetTop + was <= stage.scrollTop;
    sizeBox(b);
    if (above && b.el.offsetHeight !== was) stage.scrollTop += b.el.offsetHeight - was;
    const scale = scaleOf(b.base);
    const vp = page.getViewport({ scale });
    const ratio = window.devicePixelRatio || 1;
    b.el.style.setProperty("--total-scale-factor", String(scale));
    b.el.style.setProperty("--scale-round-x", "1px");
    b.el.style.setProperty("--scale-round-y", "1px");
    b.canvas.width = Math.floor(vp.width * ratio);
    b.canvas.height = Math.floor(vp.height * ratio);
    b.canvas.style.width = Math.floor(vp.width) + "px";
    b.canvas.style.height = Math.floor(vp.height) + "px";
    b.task = page.render({
      canvasContext: b.canvas.getContext("2d"),
      viewport: vp,
      transform: ratio === 1 ? null : [ratio, 0, 0, ratio, 0, 0],
      // ENABLE：註解只照外觀畫進 canvas；表單不變成可以填的 HTML（那是 ENABLE_FORMS）
      annotationMode: pdfjs.AnnotationMode.ENABLE,
    });
    b.task.promise.catch((e) => bad(b, run, e)); // 翻走時取消的那次，run 已經不同，不會寫

    // 文字層：pdf.js 的 TextLayer 用 textContent 放字
    await new pdfjs.TextLayer({ textContentSource: page.streamTextContent(), container: b.layer, viewport: vp }).render();
    if (run !== b.run) return;
    b.idx = textIndex(b.layer);
    paintBox(b);
    relink();

    // 連結：書內跳頁照做，外部的只顯示網址
    const notes = await page.getAnnotations({ intent: "display" });
    if (run !== b.run) return;
    for (const a of notes) {
      if (a.subtype !== "Link") continue;
      const [x1, y1] = vp.convertToViewportPoint(a.rect[0], a.rect[1]);
      const [x2, y2] = vp.convertToViewportPoint(a.rect[2], a.rect[3]);
      const el = document.createElement("a");
      Object.assign(el.style, {
        left: Math.min(x1, x2) + "px",
        top: Math.min(y1, y2) + "px",
        width: Math.abs(x2 - x1) + "px",
        height: Math.abs(y2 - y1) + "px",
      });
      const url = a.url || a.unsafeUrl;
      if (url) {
        el.title = url;
        el.onclick = () => showExternal(url);
      } else if (a.dest) {
        el.onclick = () => goDest(a.dest).catch(() => {});
      } else continue;
      b.links.append(el);
    }
  }

  // 一頁的劃線：在文字層找到字，照字的位置畫色塊；找不到就略過
  function paintBox(b) {
    b.hl.replaceChildren();
    if (!b.idx) return;
    const box = b.el.getBoundingClientRect();
    const mark = (text, cls, background, nth, h) => {
      let top = null;
      for (const r of rangeOf(b.idx, text, nth)?.getClientRects() || []) {
        if (r.width < 1 || r.height < 1) continue;
        const d = div(cls);
        Object.assign(d.style, { left: r.left - box.left + "px", top: r.top - box.top + "px", width: r.width + "px", height: r.height + "px", background });
        if (h) d.note = h;
        b.hl.append(d);
        top = top || d;
      }
      return top;
    };
    for (const h of marks.values()) if (h.page === b.p) mark(h.text, "", COLORS[h.color], h.nth, h);
    // 搜尋點到的那處：外框
    const hit = findHit && findHit.page === b.p && mark(findHit.text, "find", "", findHit.nth);
    if (hit && findHit.scroll) {
      findHit.scroll = false;
      hit.scrollIntoView({ block: "center", inline: "nearest" });
    }
  }
  repaint = () => {
    boxes.forEach(paintBox);
    relink();
  };
  hitMark = (x, y) => {
    for (const d of stage.querySelectorAll(".hl div:not(.find)")) {
      const rect = d.getBoundingClientRect();
      if (within(rect, x, y)) return { h: d.note, rect };
    }
    return null;
  };
  // 畫好的頁的頁邊標記：記號放在頁面右邊外側
  relink = () => {
    const found = [];
    let right = 0;
    for (const b of boxes) {
      if (!b.idx) continue;
      right = Math.max(right, b.el.getBoundingClientRect().right);
      for (const l of wiki.values()) {
        const r = l.page === b.p && rangeOf(b.idx, l.q)?.getClientRects()[0];
        if (r) found.push({ link: l, top: r.top });
      }
    }
    // 捲出去的不排：placeMarks 會把擠在一起的往下推，推進看得到的地方
    const m = stage.getBoundingClientRect();
    placeMarks(found.filter((f) => f.top > m.top - 20 && f.top < m.bottom), right + 6);
  };

  // 現在在第 p 頁：頁碼、進度、書籤、目錄跟著換
  function setPage(p) {
    if (p === n) return;
    n = p;
    $("where").textContent = p + " / " + doc.numPages;
    $("prev").disabled = p <= 1;
    $("next").disabled = p >= doc.numPages;
    const pct = (100 * p) / doc.numPages;
    showPct(pct);
    sawSpot(p, true);
    sendPlace({ page: p, pct: Math.floor(pct) });
    setHere({ page: p });
    drawToc();
  }
  function show(p) {
    if (p < 1 || p > doc.numPages || (p === n && !scrolled)) return;
    hideBar();
    hideCard();
    setPage(p);
    if (scrolled) return void (stage.scrollTop = boxOf(p).el.offsetTop - 8);
    stage.scrollTo(0, 0);
    $("lk").replaceChildren();
    boxes[0].p = p;
    boxes[0].base = null;
    draw(boxes[0]).catch((e) => console.warn("這一頁畫不出來：", e));
  }

  spotEnd = doc.numPages;
  seekTo = (v) => {
    show(Math.max(1, Math.round((v / 100) * doc.numPages)));
    showPct((100 * n) / doc.numPages); // 還是同一頁時，拉過的也放回去
  };

  async function goDest(dest) {
    const explicit = typeof dest === "string" ? await doc.getDestination(dest) : dest;
    if (!Array.isArray(explicit)) return;
    const ref = explicit[0];
    const index = typeof ref === "number" ? ref : await doc.getPageIndex(ref);
    leap(true);
    show(index + 1);
  }

  // 捲動：框進到上下各一個畫面內就畫，離開就清掉
  const seeing = new IntersectionObserver(
    (es) => {
      for (const e of es) {
        const b = boxes.find((x) => x.el === e.target);
        if (!b || b.near === e.isIntersecting) continue;
        b.near = e.isIntersecting;
        if (b.near) draw(b).catch((err) => console.warn("第 " + b.p + " 頁畫不出來：", err));
        else clear(b);
      }
    },
    { root: stage, rootMargin: "100% 0px" },
  );
  // 捲到哪就是哪一頁：頁首過了畫面上面三分之一（很矮的頁看它的一半）；捲到底算最後一頁
  function pageAt() {
    const top = stage.scrollTop;
    if (top > 0 && top + stage.clientHeight >= stage.scrollHeight - 2) return doc.numPages;
    let p = 1;
    for (const b of boxes) {
      if (b.el.offsetTop > top + Math.min(stage.clientHeight / 3, b.el.offsetHeight / 2)) break;
      p = b.p;
    }
    return p;
  }

  // 照現在的模式重排，留在 p 這一頁
  function build(p) {
    seeing.disconnect();
    boxes.forEach(clear);
    boxes = scrolled ? Array.from({ length: doc.numPages }, (_, i) => newBox(i + 1)) : [newBox(p)];
    stage.classList.toggle("scroll", scrolled);
    $("lk").replaceChildren();
    stage.replaceChildren(...boxes.map((b) => b.el));
    n = 0;
    if (scrolled) {
      boxes.forEach(sizeBox);
      boxes.forEach((b) => seeing.observe(b.el));
    }
    show(p);
  }
  onFlow = () => build(n);

  // 選字：放開滑鼠或鍵盤時送一次，並浮出劃線工具列。跨頁的只留開頭那一頁的（劃線照一頁存）
  const sendSelection = () => {
    const sel = window.getSelection();
    if (!String(sel || "").trim() || !sel.rangeCount) return;
    const range = sel.getRangeAt(0);
    const b = boxes.find((x) => x.layer.contains(range.startContainer));
    if (!b) return;
    if (!b.layer.contains(range.endContainer)) range.setEnd(b.layer, b.layer.childNodes.length);
    const raw = String(sel).replaceAll("\0", "").trim();
    const text = clip(raw, MAX_TEXT);
    if (!text) return;
    send({ kind: "selection", text, page: b.p });
    const nth = b.idx ? nthOf(b.idx, text, range) : 0;
    showBar({ text, raw, at: { page: b.p, nth }, clear: () => sel.removeAllRanges() }, range.getBoundingClientRect());
  };
  stage.addEventListener("mouseup", sendSelection);
  stage.addEventListener("keyup", sendSelection);
  // 手指長按、拉兩端選字沒有 mouseup：選取停下來半秒再浮出
  let finger = false;
  let picking = 0;
  stage.addEventListener("pointerdown", (e) => (finger = e.pointerType === "touch"), true);
  document.addEventListener("selectionchange", () => {
    clearTimeout(picking);
    if (finger) picking = setTimeout(() => document.activeElement !== $("hltext") && sendSelection(), 500);
  });

  turn = (d) => show(n + d);
  spot = () => {
    const b = scrolled && boxOf(n);
    return b ? { page: n, y: (stage.scrollTop - b.el.offsetTop) / Math.max(1, b.el.offsetHeight) } : { page: n };
  };
  jump = (at) => {
    if (!at.page) return;
    show(at.page);
    const b = scrolled && at.y != null && boxOf(at.page);
    if (b) stage.scrollTop = b.el.offsetTop + at.y * b.el.offsetHeight;
  };
  // 換了大小：捲動時留在同一頁的同一個地方
  const redraw = () => {
    if (!scrolled) return draw(boxes[0]).catch(() => {});
    const b = boxOf(n);
    const at = (stage.scrollTop - b.el.offsetTop) / Math.max(1, b.el.offsetHeight);
    boxes.forEach(sizeBox);
    stage.scrollTop = b.el.offsetTop + at * b.el.offsetHeight;
    for (const x of boxes) if (x.near) draw(x).catch(() => {});
  };
  let resizing = 0;
  window.addEventListener("resize", () => {
    clearTimeout(resizing);
    resizing = setTimeout(redraw, 150);
  });
  onZoom = redraw;
  onLayout = redraw;
  // 放大後、捲動時：記號跟著重排，工具列收起（一個畫格最多一次）
  let moving = 0;
  stage.addEventListener("scroll", () => {
    if (moving) return;
    moving = requestAnimationFrame(() => {
      moving = 0;
      moveBar();
      hideCard();
      relink();
      if (scrolled) setPage(pageAt());
    });
  });

  // 目錄：PDF 的 outline，每項找出第幾頁；找不到頁的略過（同網頁版 usePdfOutline）
  tocAt = () => {
    let cur = -1;
    (toc || []).forEach((t, i) => t.page <= n && (cur = i));
    return cur;
  };
  tocGo = (t) => show(t.page);
  doc
    .getOutline()
    .then(async (raw) => {
      const out = [];
      const walk = async (items, level) => {
        for (const it of items || []) {
          if (out.length >= 2000) return;
          let page = null;
          try {
            const d = typeof it.dest === "string" ? await doc.getDestination(it.dest) : it.dest;
            if (Array.isArray(d) && d[0] != null) page = (typeof d[0] === "number" ? d[0] : await doc.getPageIndex(d[0])) + 1;
          } catch {}
          if (page && typeof it.title === "string") out.push({ label: clip(it.title.trim(), 200) || "（沒標題）", level, page, spot: page });
          await walk(it.items, level + 1);
        }
      };
      await walk(raw, 0);
      return out;
    })
    .catch(() => [])
    .then((out) => {
      toc = out;
      drawToc();
    });

  // 搜尋：一頁一頁讀文字（不畫），每頁最多列 20 處
  async function findOn(p, query, max) {
    try {
      const c = await (await doc.getPage(p)).getTextContent();
      const text = c.items.map((it) => ("str" in it ? it.str : "") + (it.hasEOL ? "\n" : "")).join("").replaceAll("\0", "");
      const same = new Map(); // 這一頁同樣的字前面有幾個
      return findIn(text, query, max).map((h) => {
        const key = h.hit.replace(GAP, "");
        const nth = same.get(key) || 0;
        same.set(key, nth + 1);
        return { ...h, nth, page: p, where: "第 " + p + " 頁" };
      });
    } catch {
      return []; // 壞頁略過
    }
  }
  searchBook = async (query, add, progress) => {
    for (let p = 1; p <= doc.numPages; p++) {
      if (p % 20 === 1) progress("找中… " + p + " / " + doc.numPages + " 頁");
      for (const h of await findOn(p, query, 20)) if (!add(h)) return;
    }
  };
  findQuote = async () => {
    const from = n;
    let h = (await findOn(from, quote, 1))[0];
    for (let p = 1; seeking && !h && p <= doc.numPages; p++) if (p !== from) h = (await findOn(p, quote, 1))[0];
    return h;
  };
  findGo = (h) => {
    findHit = { page: h.page, text: h.hit, nth: h.nth, scroll: true };
    show(h.page);
    repaint();
  };
  clearFind = () => {
    findHit = null;
    repaint();
  };
  // 起始頁：?page=N（1 起算），不合格或超出範圍就第 1 頁
  const want = q.get("page") || "";
  build(/^[1-9][0-9]{0,6}$/.test(want) && Number(want) <= doc.numPages ? Number(want) : 1);
  goQuote();
}

// ---- EPUB：書頁在 epub.js 的 iframe（sandbox 沒有 allow-scripts），書裡的 script 不跑 ----

// 解壓上限：先數檔案，再真的解一次邊解邊算（zip 宣告的大小可以造假）。
// 回 zip 和每個檔真的大小（讀 CSS 前先看大小）
async function checkZip(buf) {
  const zip = await JSZip.loadAsync(buf);
  const files = Object.values(zip.files).filter((f) => !f.dir);
  if (files.length > MAX_ENTRIES) throw new Error("EPUB 裡的檔太多（" + files.length + " 個）");
  let total = 0;
  const sizes = new Map();
  for (const f of files) {
    sizes.set(f.name, 0);
    await new Promise((resolve, reject) => {
      const s = f.internalStream("uint8array");
      s.on("data", (chunk) => {
        total += chunk.length;
        sizes.set(f.name, sizes.get(f.name) + chunk.length);
        if (total > MAX_UNZIPPED) {
          s.pause();
          reject(new Error("EPUB 解開超過 500 MB，不開"));
        }
      })
        .on("error", reject)
        .on("end", resolve)
        .resume();
    });
  }
  return { zip, sizes };
}

// 書的 CSS：epub.js 會做成 blob:／data: 的 <link>，CSP 的 style-src 不放這兩種，所以改成這裡讀出來、
// 濾過、放進書頁的 inline <style>（textContent）。過濾只是多一層，真正擋對外連線的是 CSP（img-src、font-src）。
async function readBookCss(zip, sizes, book) {
  const out = [];
  let total = 0;
  for (const item of Object.values(book.packaging.manifest)) {
    if (item.type !== "text/css") continue;
    const name = safeDecode(book.resolve(item.href).replace(/^\//, ""));
    const size = sizes.get(name);
    if (size === undefined) continue;
    if (size > MAX_CSS || total + size > MAX_CSS) {
      console.warn("書的 CSS 太大，不套：", name, size);
      continue;
    }
    total += size;
    out.push(cleanCss(await zip.file(name).async("string")));
  }
  return out.join("\n");
}

// 先解開跳脫（u\72l( → url(），解完不留反斜線，瀏覽器看到的就是這裡比對過的字；
// 再拿掉註解、@import，把會載資源的函式（url、image-set、src……）改名讓那條宣告失效
function cleanCss(css) {
  css = css.replace(/\\(?:([0-9a-f]{1,6})[ \t\r\n\f]?|([\s\S]))/gi, (_, hex, ch) => {
    if (ch !== undefined) return ch === "\\" ? "" : ch;
    const c = parseInt(hex, 16);
    return c === 0x5c || c === 0 || c > 0x10ffff || (c >= 0xd800 && c <= 0xdfff) ? "" : String.fromCodePoint(c);
  });
  return css
    .replace(/\/\*[\s\S]*?(\*\/|$)/g, "")
    .replace(/@import\b[^;]*;?/gi, "")
    .replace(/\b(url|src|image|image-set|-webkit-image-set|cross-fade|-webkit-cross-fade)\s*\(/gi, "nook-blocked(");
}

function safeDecode(s) {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

// 書內連結的網址都對著這個假的來源解開；解出來還是這個來源的才是書裡的檔
const BOOK_ORIGIN = "https://nook-book.invalid";
const XHTML = "http://www.w3.org/1999/xhtml";
const XLINK = "http://www.w3.org/1999/xlink";

// epub.js 把章節 parse 完、序列化成 srcdoc 之前（spine 的 content hook）改那份 DOM，書頁拿到的已經是改好的：
// - 拿掉所有 <link>（樣式改由上面的 inline <style>），在 <head> 最前面放書的 CSS
// - 連結拿掉 href／target，網址（對這一章解開）放 data-nook-href，加 tabindex="-1"：
//   點了只會讓它拿到焦點，不導覽；主頁輪詢書頁的 activeElement 再決定（WKWebView 不跑主頁掛在書頁的 listener）
function fixSection(doc, section, css) {
  for (const l of Array.from(doc.getElementsByTagName("link"))) l.remove();
  // 書自己帶的 meta refresh（CSP 已擋，多一層）和 data-nook-href（只能是下面這段設的，免得冒充書內連結）
  for (const m of Array.from(doc.getElementsByTagName("meta"))) {
    if ((m.getAttribute("http-equiv") || "").trim().toLowerCase() === "refresh") m.remove();
  }
  for (const e of Array.from(doc.querySelectorAll("[data-nook-href]"))) e.removeAttribute("data-nook-href");
  const head = doc.getElementsByTagName("head")[0] || doc.documentElement.insertBefore(doc.createElementNS(XHTML, "head"), doc.documentElement.firstChild);
  const style = doc.createElementNS(XHTML, "style");
  style.textContent = css + "\n[data-nook-href] { cursor: pointer; text-decoration: underline; }";
  head.insertBefore(style, head.firstChild);

  const base = BOOK_ORIGIN + section.url;
  for (const tag of ["a", "area"]) {
    for (const a of Array.from(doc.getElementsByTagName(tag))) {
      const href = a.getAttribute("href") ?? a.getAttributeNS(XLINK, "href");
      a.removeAttribute("href");
      a.removeAttributeNS(XLINK, "href");
      a.removeAttribute("target");
      if (href === null) continue;
      let to = href;
      try {
        to = new URL(href.trim(), base).href;
      } catch {}
      a.setAttribute("data-nook-href", to);
      a.setAttribute("tabindex", "-1");
      a.setAttribute("title", href);
    }
  }
}

async function openEpub(buf) {
  const { zip, sizes } = await checkZip(buf);
  // base64：書裡的圖變成 data:（CSP img-src 有 data:，不用放 blob:）
  const book = ePub(buf, { replacements: "base64" });
  // 書的 CSS 由 readBookCss 放，epub.js 那一份用不到；它轉 CSS 遇到中文會丟錯、吞掉，書就一直空白
  // （原本那個 replacements 還會把書頁裡的圖換成 data:，這裡照做，少了整本都破圖）
  book.replacements = () => {
    book.spine.hooks.serialize.register((out, sec) => {
      sec.output = book.resources.substitute(out, sec.url);
    });
    return book.resources.replacements();
  };
  await book.opened;
  const bookCss = await readBookCss(zip, sizes, book);
  book.spine.hooks.content.register((doc, section) => fixSection(doc, section, bookCss));
  const el = $("epub");
  el.hidden = $("foot").hidden = false;
  // 翻頁、捲動要用 epub.js 不同的排版器，換的時候整個重做（同網頁版）；書的檔不用再讀
  let rendition = null;
  const applied = new Map(); // 已經交給 epub.js 畫的劃線（cfi → 顏色）
  let findCfi = null;
  let heard = false; // 收到過書頁裡的事件（Chromium）
  const frameOf = (c) => (c.window && c.window.frameElement) || el.querySelector("iframe");
  function render() {
    if (rendition) rendition.destroy();
    applied.clear();
    findCfi = null;
    $("lk").replaceChildren();
    rendition = book.renderTo(el, {
      width: "100%",
      height: "100%",
      spread: "none",
      ...(scrolled ? { flow: "scrolled", manager: "continuous" } : {}),
      allowScriptedContent: false,
      allowPopups: false,
    });
    rendition.hooks.content.register((contents) => {
      contents.document.addEventListener("securitypolicyviolation", onViolation); // 只有 Chromium 收得到
      contents.document.addEventListener("wheel", stay, { passive: true });
    });
    rendition.on("relocated", onMoved);
    // 書頁 iframe 裡的按鍵、點、滑也一樣算（只有 Chromium；WKWebView 不跑書頁上的 listener，靠下面的輪詢）
    const on = (type, go) =>
      rendition.on(type, (e, c) => {
        heard = true;
        const o = frameOf(c).getBoundingClientRect();
        const at = e.changedTouches ? e.changedTouches[0] : e;
        go(at.clientX + o.left, at.clientY + o.top, e);
      });
    rendition.on("keydown", (e) => (stay(), onKey(e)));
    on("touchstart", (x, y, e) => (e.touches.length > 1 ? (press = null) : down(x, y, true, e.target)));
    on("touchend", swipe);
    on("mousedown", (x, y, e) => {
      // 手指點一下會補一個 mousedown，位置、是不是用來收工具列都照 touchstart 那次的
      if (!(press && press.touch && Date.now() - press.when < 1000)) down(x, y, false, e.target);
      hideBar();
      hideCard();
      openMenu(false);
    });
    on("click", (x, y, e) => tap(x, y, e.target));
    onTheme();
    if (zoom !== 100) onZoom();
    repaint();
  }
  // 字色、底色跟著底色按鈕走，字級跟著縮放走。書頁底色要明講：iframe 的 color-scheme 跟主頁不同時，透明會被畫成白底
  onTheme = () => {
    const css = getComputedStyle(html);
    rendition.themes.override("color", css.getPropertyValue("--fg").trim());
    rendition.themes.override("background", css.getPropertyValue("--bg").trim());
  };
  onZoom = () => rendition.themes.fontSize(zoom + "%");
  onLayout = () => rendition.resize(); // 不帶大小：照框重量，之後視窗變大小也照舊跟著

  // 書頁的 iframe 沒有 allow-scripts。WKWebView 連主頁掛在書頁上的事件 listener 也不跑
  // （Mac 實測：點連結、選字、CSP 違規事件都收不到；Chromium 會跑），所以不靠書頁裡的事件：
  // - 連結：fixSection 已經拿掉 href；主頁每 0.1 秒看書頁的焦點在不在連結上（點了會拿到焦點）
  // - 選字：主頁每 0.4 秒看一次書頁的選取範圍（讀 DOM 不用在書頁跑腳本）

  // 連結的網址是書裡來的字：只有解開後落在這本書的 spine 裡的才跳，其他（javascript:、data:、http(s):、
  // nook:、書裡沒有的檔）都不導覽、不開視窗，只把網址當文字顯示
  function follow(to) {
    stopQuote();
    let u = null;
    try {
      u = new URL(to);
    } catch {}
    if (u && u.origin === BOOK_ORIGIN) {
      const path = safeDecode(u.pathname);
      const item = book.spine.spineItems.find((s) => safeDecode(s.url) === path);
      if (item) {
        status("");
        leap(true);
        return rendition.display(item.href + u.hash).catch(() => {});
      }
      return status("書裡沒有這一頁：" + clip(path, 200));
    }
    showExternal(to);
  }
  setInterval(() => {
    for (const c of rendition.getContents()) {
      const a = c.document && c.document.activeElement;
      if (!a || !a.hasAttribute || !a.hasAttribute("data-nook-href")) continue;
      const to = a.getAttribute("data-nook-href");
      a.blur();
      follow(to);
    }
  }, 100);

  // 劃線：epub.js 的 annotations 會在章節重畫時自己再套上。
  // cfi 對不到書裡的字時 epub.js 會丟錯，那筆就拿掉
  repaint = () => {
    // 刪掉的（marks 裡已經沒有）先拿掉
    const live = new Set([...marks.values()].map((h) => h.cfi));
    for (const c of [...applied.keys()]) {
      if (live.has(c)) continue;
      rendition.annotations.remove(c, "highlight");
      applied.delete(c);
    }
    for (const h of marks.values()) {
      if (applied.get(h.cfi) === h.color) continue;
      if (applied.has(h.cfi)) rendition.annotations.remove(h.cfi, "highlight");
      applied.set(h.cfi, h.color);
      try {
        rendition.annotations.highlight(h.cfi, {}, undefined, "nook-hl", { fill: COLORS[h.color], "fill-opacity": "0.4" });
      } catch (e) {
        console.warn("劃線畫不上：", e);
        rendition.annotations.remove(h.cfi, "highlight");
      }
    }
  };

  // 頁邊標記：在畫出來的章節裡找原句，只標看得到的那欄，記號放在書頁右邊的空白
  relink = () => {
    const box = $("epub").getBoundingClientRect();
    const found = [];
    for (const c of rendition.getContents()) {
      const f = frameOf(c);
      if (!f || !c.document || !c.document.body) continue;
      const o = f.getBoundingClientRect();
      const idx = textIndex(c.document.body);
      for (const l of wiki.values()) {
        const b = rangeOf(idx, l.q)?.getClientRects()[0];
        if (b && b.left + o.left >= box.left && b.left + o.left < box.right) found.push({ link: l, top: b.top + o.top });
      }
    }
    placeMarks(found, box.right + 4);
  };

  jump = (at) => at.cfi && rendition.display(at.cfi).catch(() => {});

  // 劃線是 epub.js 畫在主頁的 <svg>（不收點擊），照它的方塊找
  const rectsOf = (g) => Array.from(g.querySelectorAll("rect"), (x) => x.getBoundingClientRect());
  hitMark = (x, y) => {
    for (const g of el.querySelectorAll("g.nook-hl")) {
      const rect = rectsOf(g).find((b) => within(b, x, y));
      const h = rect && marks.get(g.dataset.epubcfi);
      if (h) return { h, rect };
    }
    return null;
  };
  picked = () => rendition.getContents().some((c) => c.window && !c.window.getSelection().isCollapsed) || !window.getSelection().isCollapsed;

  // 整本的幾 %：照每章的檔案大小分（不用整本掃一遍），章裡照第幾頁
  const items = book.spine.spineItems;
  const weight = items.map((s) => sizes.get(safeDecode(s.url).replace(/^\//, "")) || 1);
  const before = weight.map((_, i) => weight.slice(0, i).reduce((a, b) => a + b, 0));
  const whole = weight.reduce((a, b) => a + b, 0) || 1;
  spotEnd = items.length - 1;
  // 載入一章（不畫）給 go 用，用完放掉；讀不到回 null
  async function inSection(sec, go) {
    try {
      await sec.load(book.load.bind(book));
      return go(sec.document.body || sec.document.querySelector("body"));
    } catch {
      return null;
    } finally {
      sec.unload();
    }
  }
  seekTo = async (v) => {
    const to = (v / 100) * whole;
    let i = before.findIndex((b, k) => to < b + weight[k]);
    if (i < 0) i = items.length - 1;
    const sec = items[i];
    const frac = Math.min(1, (to - before[i]) / weight[i]);
    const cfi = await inSection(sec, (body) => {
      const { at } = textIndex(body);
      if (!at.length) return null;
      const r = body.ownerDocument.createRange();
      r.setStart(...at[Math.floor(frac * (at.length - 1))]);
      return sec.cfiFromRange(r);
    });
    rendition.display(okCfi(cfi) ? cfi : sec.href).catch(() => {});
  };
  findQuote = async () => {
    const want = q.get("cfi");
    const first = okCfi(want) && book.spine.get(want);
    for (const sec of [first, ...items.filter((s) => s !== first)]) {
      if (!seeking) break;
      const cfi = sec && (await inSection(sec, (body) => {
        const hit = findIn(body.textContent, quote, 1)[0];
        const r = hit && rangeOf(textIndex(body), hit.hit);
        return r && sec.cfiFromRange(r);
      }));
      if (okCfi(cfi)) return { cfi };
    }
    return null;
  };

  // 目錄：書的 nav／ncx。只跳到這本書 spine 裡有的檔（對不上路徑時照檔名找）
  const file = (href) => safeDecode(String(href).split("#")[0]).split("/").pop();
  const sectionOf = (href) => book.spine.get(String(href).split("#")[0]) || book.spine.spineItems.find((x) => file(x.href) === file(href));
  let curHref = "";
  tocAt = () => {
    let cur = -1;
    (toc || []).forEach((t, i) => file(t.href) === file(curHref) && cur < 0 && (cur = i));
    return cur;
  };
  // 跳到書裡某個檔（目錄、Wiki 的「原書 · 本章」）：# 後面對不到就開那個檔的開頭；書裡沒有回 null
  const goHref = (href) => {
    const sec = sectionOf(href);
    const hash = String(href).split("#")[1];
    return sec ? rendition.display(sec.href + (hash ? "#" + hash : "")).catch(() => rendition.display(sec.href)) : null;
  };
  tocGo = (t) => {
    const go = goHref(t.href);
    if (!go) return status("書裡沒有這一頁：" + clip(t.href, 200));
    go.catch(() => {});
  };
  book.loaded.navigation
    .then((nav) => {
      const out = [];
      const walk = (items, level) => {
        for (const it of items || []) {
          if (out.length >= 2000) return;
          if (typeof it.href === "string" && typeof it.label === "string") out.push({ label: clip(it.label.trim(), 200) || "（沒標題）", level, href: it.href, spot: (sectionOf(it.href) || {}).index });
          walk(it.subitems, level + 1);
        }
      };
      walk(nav && nav.toc, 0);
      return out;
    })
    .catch(() => [])
    .then((out) => {
      toc = out;
      drawToc();
    });

  // 搜尋：一章一章載入原文找（不畫），找完就放掉；點了跳過去並在那處畫底線
  const chapterOf = (sec) => {
    const t = (toc || []).find((x) => file(x.href) === file(sec.href));
    return t ? clip(t.label, 12) : "";
  };
  searchBook = async (query, add, progress) => {
    const items = book.spine.spineItems;
    for (let i = 0; i < items.length; i++) {
      progress("找中… " + (i + 1) + " / " + items.length + " 章");
      const sec = items[i];
      let found = [];
      try {
        await sec.load(book.load.bind(book));
        found = sec.search ? sec.search(query) : sec.find(query);
      } catch {
        continue; // 讀不到的章略過
      } finally {
        sec.unload();
      }
      for (const f of found.slice(0, 50)) {
        if (!f || !okCfi(f.cfi) || typeof f.excerpt !== "string") continue;
        const parts = findIn(f.excerpt, query, 1)[0] || { before: clip(f.excerpt, 60), hit: "", after: "" };
        if (!add({ ...parts, cfi: f.cfi, where: chapterOf(sec) })) return;
      }
    }
  };
  clearFind = () => {
    if (findCfi) rendition.annotations.remove(findCfi, "underline");
    findCfi = null;
  };
  findGo = (h) => {
    clearFind();
    findCfi = h.cfi;
    try {
      const accent = getComputedStyle(html).getPropertyValue("--accent").trim();
      rendition.annotations.underline(h.cfi, {}, undefined, "nook-find", { stroke: accent, "stroke-opacity": "1", "stroke-width": "2" });
    } catch {}
    rendition.display(h.cfi).catch(() => {});
  };

  // 手機螢幕倍率不是整數時 scrollLeft 會少零點幾，epub.js 往下取整就少一頁（頁碼、%、到底了沒都錯）：翻頁時自己算
  function fixPage(loc) {
    const m = rendition.manager;
    const p = loc && loc.start && loc.start.displayed;
    if (scrolled || !p || !m || !m.layout || m.settings.direction === "rtl") return;
    p.page = loc.end.displayed.page = Math.min(p.total, Math.round(scroller().scrollLeft / m.layout.pageWidth) + 1);
    loc.atStart = loc.start.index === book.spine.first().index && p.page === 1;
    loc.atEnd = loc.end.index === book.spine.last().index && p.page >= p.total;
  }
  function onMoved(loc) {
    fixPage(loc);
    moveBar();
    hideCard();
    setTimeout(relink, 0);
    curHref = (loc && loc.start && loc.start.href) || "";
    // 目錄的讀過：看到開頭記 1，看到章的最後一頁記 2
    const end = loc && loc.end;
    if (end && Number.isSafeInteger(end.index)) {
      for (let i = loc.start.index; i < end.index; i++) sawSpot(i, true);
      sawSpot(end.index, loc.atEnd || (end.displayed && end.displayed.page >= end.displayed.total));
    }
    drawToc();
    const cfi = loc && loc.start && loc.start.cfi;
    const p = loc && loc.start && loc.start.displayed;
    if (typeof cfi === "string" && cfi.length <= MAX_CFI) {
      // 沒算 locations（整本要掃一遍）：照章的大小、章裡第幾頁估百分比，標籤寫「約」
      const i = Number.isSafeInteger(loc.start.index) ? loc.start.index : 0;
      const frac = p && p.total > 0 ? (p.page - 1) / p.total : 0;
      const v = loc.atEnd ? 100 : (100 * (before[i] + frac * weight[i])) / whole;
      const pct = Math.floor(v);
      showPct(v);
      sendPlace({ cfi, pct });
      setHere({ cfi, pct });
    }
    $("where").textContent = p ? p.page + " / " + p.total : "";
    $("prev").disabled = !!(loc && loc.atStart);
    $("next").disabled = !!(loc && loc.atEnd);
  }
  // 捲動中記號先拿掉，停下來（relocated）再排。epub.js 會略過自己捲完後的第一次捲動事件，
  // 一下就捲到底時不會再有事件、接不上下一章，所以停下來自己再看一次
  let still = 0;
  el.addEventListener(
    "scroll",
    () => {
      moveBar();
      hideCard();
      $("lk").replaceChildren();
      clearTimeout(still);
      const m = rendition.manager;
      still = setTimeout(() => scrolled && m === rendition.manager && m.q.enqueue(() => m.check()), 200);
    },
    true, // 捲的是 epub.js 放在裡面的框，scroll 不冒泡
  );
  // 書限了寬，滑鼠停在兩旁的空白上滾動也要捲
  document.querySelector("main").addEventListener("wheel", (e) => e.target.tagName === "MAIN" && scrolled && scroller().scrollBy(0, e.deltaY));

  // 選取範圍連續兩次一樣（拖完了）才送，同一段只送一次
  let seen = "";
  let sent = "";
  const carets = new WeakMap(); // 書頁 → 上次看到的游標
  setInterval(() => {
    for (const c of rendition.getContents()) {
      const sel = c.window && c.window.getSelection();
      const text = String(sel || "").trim();
      if (!text || !sel.rangeCount) continue;
      if (text !== seen) seen = text;
      else if (text !== sent) {
        sent = text;
        const range = sel.getRangeAt(0);
        const cfi = c.cfiFromRange(range);
        if (okCfi(cfi)) {
          const t = clip(text, MAX_TEXT);
          press = null;
          send({ kind: "selection", text: t, cfi });
          // 書頁裡的座標加上 iframe 在主頁的位置
          const o = frameOf(c).getBoundingClientRect();
          const r = range.getBoundingClientRect();
          showBar({ text: t, raw: text, at: { cfi }, clear: () => sel.removeAllRanges() }, { left: r.left + o.left, top: r.top + o.top, bottom: r.bottom + o.top });
        }
      }
      return;
    }
    seen = sent = "";
    // 書頁裡點別處（選取沒了）就收起；在寫筆記時不收（WKWebView 收不到書頁裡的點擊）
    if (pick && !pick.edit && document.activeElement !== $("hltext")) hideBar();
    if (!heard) tapped();
  }, 400);
  // WKWebView 收不到書頁裡的點擊：點了字會留下游標，游標換了位置又落在劃線上，就當作點了那筆
  function tapped() {
    for (const c of rendition.getContents()) {
      const sel = c.window && c.window.getSelection();
      if (!sel || !sel.rangeCount) continue;
      const r = sel.getRangeAt(0).cloneRange();
      const was = carets.get(c.document);
      if (was && was.node === r.startContainer && was.off === r.startOffset) continue;
      carets.set(c.document, { node: r.startContainer, off: r.startOffset });
      if (r.startContainer.nodeType !== 3 || r.startOffset >= r.startContainer.length) continue;
      r.setEnd(r.startContainer, r.startOffset + 1);
      const b = r.getBoundingClientRect();
      const o = frameOf(c).getBoundingClientRect();
      const hit = hitMark(b.left + o.left + b.width / 2, b.top + o.top + b.height / 2);
      hit ? openMark(hit) : pick && pick.edit && hideBar();
    }
    // 沒在選字：把焦點還給主頁，鍵盤才翻得了頁（iframe.blur() 在 WKWebView 沒用）
    if (document.activeElement && document.activeElement.tagName === "IFRAME") window.focus();
  }

  turn = (d) => (d < 0 ? rendition.prev() : rendition.next());
  book.loaded.metadata.then((m) => fileTitle(m && m.title)).catch(() => {});
  // 起始位置：?cfi=epubcfi(...)，不合格或打不開就從頭
  const open = (cfi) => (okCfi(cfi) ? rendition.display(cfi).catch(() => rendition.display()) : rendition.display());
  onFlow = () => {
    const at = here && here.cfi;
    render();
    return open(at).catch((e) => status("換不過去：" + e.message, true));
  };
  render();
  // ?href=：Wiki「原書 · 本章」那章，先於上次讀到的 ?cfi=；書裡沒有那個檔或打不開就照 cfi
  const chap = q.get("href") || "";
  const go = chap.length <= MAX_HREF && goHref(chap);
  await (go ? go.catch(() => open(q.get("cfi"))) : open(q.get("cfi")));
  goQuote();
}

main().catch((e) => {
  status("開不了這本書：" + (e && e.message ? e.message : e), true);
  toc = toc || [];
  drawToc();
});
