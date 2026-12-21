# web/vendor：閱讀器用的第三方 JS

編進執行檔（`crates/nook-desktop/src/web/mod.rs` 的 `FILES`，`include_bytes!`），從 `nook://app/` 回，不從 CDN 載。
2026-12-15 從 registry.npmjs.org 抓 tarball，放進一個空資料夾解開，核過 npm 給的 integrity（sha512），只拷下面這些檔。

| 套件 | 版本 | 授權 | 來源 tarball | npm integrity |
|---|---|---|---|---|
| pdfjs-dist | 6.5.438 | Apache-2.0 | https://registry.npmjs.org/pdfjs-dist/-/pdfjs-dist-6.5.438.tgz | sha512-vg8Pw1x+AFKy4AMDvhuWl5cOYV8d698UoEANoFFhc79hqXDnZQqnOXoxw3HG907WHOg1JYOvLhP756boddFxpA== |
| epubjs | 0.3.93 | BSD-2-Clause | https://registry.npmjs.org/epubjs/-/epubjs-0.3.93.tgz | sha512-c06pNSdBxcXv3dZSbXAVLE1/pmleRhOT6mXNZo6INKmvuKpYB65MwU/lO7830czCtjIiK9i+KR+3S+p0wtljrw== |
| jszip | 3.10.2 | MIT 或 GPL-3.0-or-later（選 MIT） | https://registry.npmjs.org/jszip/-/jszip-3.10.2.tgz | sha512-3l+rb15IOWtUhU0H5MFqES/T6Kh7abYwjosBey/vD6hDt8zoEffkSC5Ws5SGtgVw3gBx2NEbhTeSW1+kWkpyTQ== |

| 檔案 | 從 tarball 的哪裡 | 網址 | sha256 |
|---|---|---|---|
| pdf.min.mjs | package/legacy/build/pdf.min.mjs | nook://app/pdf.mjs | 522ad2c83bc8a0010e7f0cc60d0892b77c8d2bf2c9702dc12288311d94270f42 |
| pdf.worker.min.mjs | package/legacy/build/pdf.worker.min.mjs | nook://app/pdf.worker.mjs | b4c8353ded0d88d2e2009574a29eb4e0c3ff7e942ecdf51ef5f71566a9667f31 |
| epub.min.js | package/dist/epub.min.js | nook://app/epub.js | 06eae15745107b4aa508c95538275251f69bfb9f1175621fc458d9f42ed082d4 |
| jszip.min.js | package/dist/jszip.min.js | nook://app/jszip.js | 7f839b2d4688b845c105ebf5d2f9803075f91ea0fe72bdaac176c3a04dd3d2c1 |
| LICENSE-pdfjs | package/LICENSE | （不回） | 0d542e0c8804e39aa7f37eb00da5a762149dc682d7829451287e11b938e94594 |
| LICENSE-epubjs | package/license | （不回） | 8663e726f4194e1a34913b223c2e4745ed06f3ec645a66a41ab70b735070b692 |
| LICENSE-jszip.md | package/LICENSE.markdown | （不回） | 566c953c6090b1218ca6217dd7359d45dde46581968586dc607d59a78af6a9c4 |

核對：`shasum -a 256 web/vendor/*`。

## 為什麼選這些 build

- pdf.js 用 **legacy** build：帶了舊瀏覽器的 polyfill，WKWebView（macOS 13+）和 Android System WebView 都能跑；一般 build 只保證最新的瀏覽器。
  不帶 `wasm/`（openjpeg、jbig2、qcms、quickjs）、`cmaps/`、`standard_fonts/`、`pdf.sandbox`：CSP 沒有 `wasm-unsafe-eval`，
  reader.js 設 `useWasm:false`；PDF 的 JS 不跑，所以不要 sandbox（quickjs）。影響：JPEG2000、JBIG2 的圖畫不出來，
  CJK 沒內嵌字型、要 CMap 的 PDF 可能缺字（之後要的話再把 cmaps 編進來，同一個 tarball 的檔）。
- epub.js 用 `dist/epub.min.js`（不是 legacy）：它把 JSZip 當外部，要先載 jszip.js（全域 `JSZip`）。
  裡面打包了 @xmldom/xmldom（MIT）、core-js（MIT）、lodash（MIT）、localforage（Apache-2.0）、marks-pane（BSD-2-Clause）、
  event-emitter（ISC）、path-webpack（MIT），授權見各套件；epub.js 自己的 license 檔沒列它們。
- jszip.min.js 裡打包了 pako（MIT 和 Zlib）、lie（MIT）、setimmediate（MIT）。

## 已知 CVE（2026-12-15 查 GitHub Advisory Database，`gh api /advisories?ecosystem=npm&affects=<套件>`）

| 套件 | 公告 | 影響範圍 | 修好的版本 | 這裡的版本 |
|---|---|---|---|---|
| pdfjs-dist | CVE-2026-16633（GHSA-hq66-cqwq-w95j，高）：打開惡意 PDF 可以跑任意 JS | >= 5.6.83, < 6.2.108 | 6.2.108 | 6.5.438，不受影響 |
| pdfjs-dist | CVE-2024-4367（GHSA-wgrm-67xf-hhpq，高）：FontMatrix 注入，`isEvalSupported` 開著時跑任意 JS | <= 4.1.392 | 4.2.67 | 不受影響 |
| pdfjs-dist | CVE-2018-5158（高） | < 2.0.550 | 2.0.550 | 不受影響 |
| epubjs | CVE-2021-33040（GHSA-c6rp-xvqv-mwmf，中）：iframe view 的 XSS | < 0.3.89 | 0.3.89 | 0.3.93，不受影響 |
| jszip | CVE-2022-48285（GHSA-36fh-84j7-cv5h，中）：loadAsync 的路徑穿越（zip slip） | < 3.8.0 | 3.8.0 | 3.10.2，不受影響；我們也不把解出來的檔寫到磁碟 |
| jszip | CVE-2021-23413（GHSA-jg8v-48h5-wgxg，中）：prototype pollution | < 3.7.0 | 3.7.0 | 不受影響 |

epub.js 0.3.93 是 npm 上 `latest`（`0.5.0-alpha.3` 是 alpha，不用）。它幾年沒大改，書頁隔離不靠它：
`allowScriptedContent:false` 讓 iframe 的 sandbox 沒有 `allow-scripts`，加上主頁的 CSP（書頁 srcdoc 沿用）。

## 更新的做法

抓新的 tarball 到一個空資料夾、核 integrity、只拷上面這幾個檔、更新這兩張表的版本和 sha256、重查 CVE；
`cargo test -p nook-desktop` 會核對 FILES 裡的檔都在。
