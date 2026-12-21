"use strict";
// 只在 debug build 有：test-csp.js 放在 srcdoc 子框架裡跑，看子框架碰得到哪些 bridge，再試著送訊息（Rust 應該丟掉）。
const r = {
  ipc: typeof window.ipc,
  webkit: !!(window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.ipc),
  chrome: !!(window.chrome && window.chrome.webview),
};
const msg = JSON.stringify({ kind: "ready" });
try { if (r.webkit) window.webkit.messageHandlers.ipc.postMessage(msg); } catch (e) {}
try { if (r.chrome) window.chrome.webview.postMessage(msg); } catch (e) {}
parent.postMessage({ frame: r }, "*");
