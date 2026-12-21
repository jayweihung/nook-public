"use strict";
// 只在 debug build 有（test-csp.html）：同源的 JS 能跑，inline script 和對外連線被 CSP 擋下，
// nook://app/ 沒有的檔、/book/ 不合法的 id 回 404，子框架碰不到 window.ipc。

function show(id, text, ok) {
  const el = document.getElementById(id);
  el.textContent = text;
  el.className = ok ? "ok" : "bad";
}

const blocked = [];
document.addEventListener("securitypolicyviolation", (e) => {
  blocked.push(e.violatedDirective + " → " + (e.blockedURI || "inline"));
  show("csp", "CSP 擋下的：" + blocked.join("；"), true);
});

show("js", "JS OK（test-csp.js 從 nook://app/ 載入、跑起來了）", true);

show("inline", window.__inlineRan ? "inline script：跑了（CSP 沒擋！）" : "inline script：被擋 ✓", !window.__inlineRan);

fetch("https://example.com").then(
  () => show("fetch", "fetch https://example.com：連上了（CSP 沒擋！）", false),
  (err) => show("fetch", "fetch https://example.com：被擋 ✓（" + err.name + "）", true),
);

// 一個不存在的檔、一個想跳出 web/ 的路徑：協定都該回 404（圖載不到）
const tries = ["nope.png", "%2e%2e/Cargo.toml"];
let failed = 0;
for (const src of tries) {
  const img = new Image();
  img.onload = () => show("missing", "nook://app/" + src + "：載到了（應該 404！）", false);
  img.onerror = () => {
    failed += 1;
    if (failed === tries.length) show("missing", "nook://app/ 沒有的檔、%2e%2e 跳出：都載不到 ✓（" + tries.join("、") + "）", true);
  };
  img.src = src;
}

// /book/：不是 1–12 位數字、不在快取裡的，一律 404
const books = ["book/abc", "book/0", "book/007", "book/1000000000000", "book/..%2f..%2fCargo.toml", "book/999999999999"];
Promise.all(books.map((b) => fetch(b).then((r) => b + " " + r.status, (e) => b + " " + e.name))).then((rs) => {
  const ok = rs.every((r) => r.endsWith(" 404"));
  show("book", "nook://app/book/：" + rs.join("、") + (ok ? " ✓" : "（應該都 404！）"), ok);
});

// 子框架（srcdoc，沒有 sandbox，讓它能跑同源的 test-frame.js）：wry 只在主框架注入 window.ipc；
// Mac 的子框架碰得到 webkit.messageHandlers.ipc，它送的訊息 Rust 要照網址（about:srcdoc）丟掉（看 Rust 的 log）
addEventListener("message", (e) => {
  if (!e.data || !e.data.frame) return;
  const f = e.data.frame;
  show("frame", "子框架：window.ipc " + f.ipc + "、webkit.messageHandlers.ipc " + (f.webkit ? "碰得到（Rust 照網址丟掉）" : "沒有") + "、chrome.webview " + (f.chrome ? "有" : "沒有"), f.ipc === "undefined");
});
const frame = document.createElement("iframe");
frame.srcdoc = '<!DOCTYPE html><script src="' + new URL("test-frame.js", location.href).href + '"></' + "script>";
frame.style.cssText = "width:1px;height:1px;border:0";
document.body.appendChild(frame);
setTimeout(() => { if (document.getElementById("frame").className === "wait") show("frame", "子框架：沒回報（腳本沒跑）", false); }, 2000);

if (window.ipc) window.ipc.postMessage(JSON.stringify({ kind: "ready" }));
