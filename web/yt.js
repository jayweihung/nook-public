'use strict';
// 熱門影片頁：跟 YouTube 嵌入播放器（nocookie）用 IFrame API 的 postMessage 說話，拿播到哪回報 App；再畫背光、玻璃外框、字卡。
// 只收 origin 是 nocookie、source 是那個 iframe 的訊息，只取數字；id 是 App 放進頁面的，App 收到還會再比對自己開的那支。
// Mac 的頁面掛在 https 的 base URL，拿不到 nook://app/ 的檔：這支由 App 注入（WKUserScript，只放主框架），
// 頁面 CSP 是 script-src 'none'、style-src 'none'；樣式在這裡用 CSSOM 設（adoptedStyleSheets），不另外放 CSS 檔。
// 外型照搬 Herdr 熱門的播放頁（quarktech 的 yt.html）。iframe 跨來源讀不到畫面，背光的圖用 i.ytimg.com：
// App 給了預覽小圖（board）就照播放秒數取那一格，沒有或壞掉就用縮圖輪播。小圖沒有 CORS，所以用 CSS 的 background 切格。
const CSS = `
  :root { --c: #6ff7ff; --mg: #ff4fd8; --v: #9b7bff; --m: clamp(24px, 8vmin, 96px); --gap: clamp(10px, 2.2vmin, 20px); --card: 96px; }
  * { box-sizing: border-box; }
  html, body { margin: 0; height: 100%; overflow: hidden; }
  body { background: #020307; color: #eef3ff; font: 14px/1.5 -apple-system, "PingFang TC", "Noto Sans TC", sans-serif; }
  body.off { --card: 0px; }
  body.noglow { background: #000; }
  body.noglow .amb, body.noglow .dark { display: none; }
  .mono { font-family: ui-monospace, "SF Mono", Menlo, monospace; letter-spacing: .8px; }

  /* 背光：兩層交叉淡入（換格時新的一層淡入、舊的收掉） */
  .amb { position: fixed; inset: 0; overflow: hidden; opacity: 0; transition: opacity 1.8s; pointer-events: none; }
  .amb.on { opacity: 1; }
  .amb > i { position: absolute; background-repeat: no-repeat; }
  .base { inset: -20%; filter: blur(70px) saturate(1.6) brightness(.45); animation: breathe 9s ease-in-out infinite alternate; }
  /* 四邊：畫面那一邊的顏色往外拉，往影片那側、兩端都淡掉，四條接起來不見縫 */
  .edge { filter: blur(42px) saturate(1.5) brightness(.8); opacity: .85; }
  .edge.t { left: -10%; right: -10%; top: -6%; height: 56%;
    -webkit-mask: linear-gradient(transparent, #000 70%, transparent), linear-gradient(90deg, transparent, #000 25%, #000 75%, transparent); -webkit-mask-composite: source-in;
    mask: linear-gradient(transparent, #000 70%, transparent), linear-gradient(90deg, transparent, #000 25%, #000 75%, transparent); mask-composite: intersect; }
  .edge.b { left: -10%; right: -10%; bottom: -6%; height: 56%;
    -webkit-mask: linear-gradient(transparent, #000 30%, transparent), linear-gradient(90deg, transparent, #000 25%, #000 75%, transparent); -webkit-mask-composite: source-in;
    mask: linear-gradient(transparent, #000 30%, transparent), linear-gradient(90deg, transparent, #000 25%, #000 75%, transparent); mask-composite: intersect; }
  .edge.l { top: -10%; bottom: -10%; left: -6%; width: 56%;
    -webkit-mask: linear-gradient(90deg, transparent, #000 70%, transparent), linear-gradient(transparent, #000 35%, #000 65%, transparent); -webkit-mask-composite: source-in;
    mask: linear-gradient(90deg, transparent, #000 70%, transparent), linear-gradient(transparent, #000 35%, #000 65%, transparent); mask-composite: intersect; }
  .edge.r { top: -10%; bottom: -10%; right: -6%; width: 56%;
    -webkit-mask: linear-gradient(90deg, transparent, #000 30%, transparent), linear-gradient(transparent, #000 35%, #000 65%, transparent); -webkit-mask-composite: source-in;
    mask: linear-gradient(90deg, transparent, #000 30%, transparent), linear-gradient(transparent, #000 35%, #000 65%, transparent); mask-composite: intersect; }
  /* 極光：同一格畫面放大成六成、飄來飄去，顏色跟背光同一組。storyboard 是整張拼圖，不能 repeat，所以用一個置中的框 */
  .aurora { position: absolute; inset: -30%; mix-blend-mode: screen; opacity: .55; animation: drift 14s ease-in-out infinite alternate; }
  .aurora i { position: absolute; left: 20%; top: 20%; width: 60%; height: 60%; background-repeat: no-repeat; filter: blur(60px) saturate(2) brightness(.55); }
  .dark { position: fixed; inset: 0; pointer-events: none; background: radial-gradient(ellipse at center, transparent 40%, rgba(0, 0, 0, .55)); }

  .layout { position: fixed; inset: 0; z-index: 2; display: flex; flex-direction: column; align-items: center; justify-content: center; padding: var(--m); gap: var(--gap); }

  /* A：玻璃艙。寬度＝放得進「整頁扣掉四邊 m、字卡、上下兩列」的最大 16:9；字卡收起時字卡算 0，影片變大 */
  .pod { position: relative; width: min(100%, (100vh - 2 * var(--m) - var(--card) - 64px) * 16 / 9); transition: width .4s; padding: 8px 9px 9px; border-radius: 18px;
    background: linear-gradient(rgba(4, 8, 16, .42), rgba(4, 8, 16, .42)), linear-gradient(135deg, rgba(255, 255, 255, .13), rgba(255, 255, 255, .03)); backdrop-filter: blur(18px) saturate(1.5); -webkit-backdrop-filter: blur(18px) saturate(1.5);
    box-shadow: 0 25px 60px rgba(0, 0, 0, .5), 0 0 60px rgba(111, 247, 255, .12); }
  .pod::before { content: ""; position: absolute; inset: 0; border-radius: inherit; padding: 1.5px; background: linear-gradient(120deg, var(--c), var(--v), #ff8bd6, #ffe08a, var(--c));
    background-size: 300% 300%; animation: hue 6s linear infinite; -webkit-mask: linear-gradient(#000 0 0) content-box, linear-gradient(#000 0 0); -webkit-mask-composite: xor; mask-composite: exclude; pointer-events: none; }
  .row { display: flex; justify-content: space-between; align-items: center; gap: 8px; font-size: 10.5px; color: #c4ecff; padding: 0 4px; white-space: nowrap; }
  .row > span:first-child { min-width: 0; overflow: hidden; text-overflow: ellipsis; }
  .row.top { padding-bottom: 6px; } .row.bot { padding-top: 7px; color: #c8d6ee; }
  .live { color: var(--mg); animation: blink 1.4s infinite; }
  .shot { position: relative; width: 100%; aspect-ratio: 16 / 9; border-radius: 11px; overflow: hidden; background: #000; box-shadow: 0 0 0 1px rgba(255, 255, 255, .08); }
  .shot iframe { position: absolute; inset: 0; display: block; border: 0; width: 100%; height: 100%; }
  .prog { position: relative; height: 3px; margin: 6px 4px 0; background: rgba(255, 255, 255, .15); border-radius: 2px; }
  .prog::before { content: ""; position: absolute; inset: 0 auto 0 0; width: var(--p, 0%); background: linear-gradient(90deg, var(--mg), var(--c)); box-shadow: 0 0 8px var(--c); border-radius: 2px; transition: width .25s linear; }
  .eq { display: inline-flex; gap: 2px; align-items: flex-end; height: 11px; vertical-align: -1px; } .eq i { width: 3px; height: 25%; background: currentColor; animation: eq 1s ease-in-out infinite; }
  .eq i:nth-child(2) { animation-delay: -.3s; } .eq i:nth-child(3) { animation-delay: -.6s; } .eq i:nth-child(4) { animation-delay: -.15s; }
  body:not(.playing) .eq i { animation-play-state: paused; }
  .tog { cursor: pointer; border: 1px solid rgba(111, 247, 255, .45); border-radius: 999px; padding: 0 7px; color: var(--c); background: rgba(5, 15, 25, .4); font: inherit; }
  .tog:hover { box-shadow: 0 0 0 2px rgba(111, 247, 255, .4); }

  /* H：玻璃字卡，現在這句＋下一句淡淡的；按「字卡」收起，影片接收它的位置 */
  .card { position: relative; width: min(100%, 560px); padding: 10px 16px 11px; border-radius: 14px; text-align: center;
    background: linear-gradient(rgba(4, 8, 16, .42), rgba(4, 8, 16, .42)), rgba(255, 255, 255, .09); border: 1px solid rgba(255, 255, 255, .18); backdrop-filter: blur(16px) saturate(1.4); -webkit-backdrop-filter: blur(16px) saturate(1.4);
    box-shadow: 0 12px 40px rgba(0, 0, 0, .45); transition: opacity .4s, transform .4s, max-height .4s, padding .4s, margin .4s; max-height: 120px; overflow: hidden; }
  .card .now { font-size: clamp(14px, 2.6vmin, 22px); font-weight: 600; color: #fff; text-shadow: 0 0 18px rgba(111, 247, 255, .35); min-height: 1.5em; transition: opacity .35s; }
  .card .next { font-size: clamp(11px, 1.8vmin, 14px); color: rgba(226, 234, 255, .8); margin-top: 2px; min-height: 1.4em; transition: opacity .35s; }
  .card .now, .card .next { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .card .src { font-size: 9.5px; color: rgba(200, 222, 240, .8); margin-top: 4px; min-height: 1.4em; }
  .off .card { opacity: 0; transform: translateY(8px); max-height: 0; padding-top: 0; padding-bottom: 0; margin-top: calc(-1 * var(--gap)); }

  @keyframes hue { to { background-position: 300% 0; } }
  @keyframes blink { 50% { opacity: .25; } }
  @keyframes eq { 0%, 100% { height: 25%; } 50% { height: 100%; } }
  @keyframes drift { from { transform: translate(-8%, -5%) scale(1); } to { transform: translate(8%, 5%) scale(1.15); } }
  @keyframes breathe { from { opacity: .85; } to { opacity: 1; } }
  /* 手機縮成角落的小播放器：只剩影片 */
  @media (max-height: 240px) {
    .layout { padding: 0; } .row, .prog, .card, .amb, .dark, .pod::before { display: none; }
    .pod { width: min(100%, 100vh * 16 / 9); padding: 0; border-radius: 0; box-shadow: none; transition: none; } .shot { border-radius: 0; box-shadow: none; }
  }
  @media (prefers-reduced-motion: reduce) { *, *::before, *::after { animation: none !important; } }
`;
const nookYt = () => {
  const ORIGIN = 'https://www.youtube-nocookie.com';
  const $ = (i) => document.getElementById(i);
  const f = $('v');
  if (!f) return;
  const id = f.dataset.id;
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(CSS);
  document.adoptedStyleSheets = [sheet];
  const send = (m) => window.ipc && window.ipc.postMessage(JSON.stringify(m));
  const post = (m) => f.contentWindow && f.contentWindow.postMessage(JSON.stringify(Object.assign(m, { id: 1, channel: 'widget' })), ORIGIN);
  let t = null;
  let playing = false;
  let heard = false;
  // App 切到別頁（hold）：在播的先暫停，回來接著播；這段時間自己開播的也停住
  let hold = false;
  let held = false;
  let ended = false;
  let vol; // App 給過才設（手機聽歌的音量條）
  const volume = () => { if (vol !== undefined) post({ event: 'command', func: 'setVolume', args: [vol] }); };
  const play = (on) => post({ event: 'command', func: on ? 'playVideo' : 'pauseVideo', args: [] });
  // 手機回到前景時，這裡比畫面先知道；還藏著就叫播放會被瀏覽器擋掉，等看得到再播
  const resume = () => { if (!hold && held && !document.hidden) { held = false; play(true); } };
  document.addEventListener('visibilitychange', resume);
  // 播放器大約每半秒回報一次秒數，中間用經過的時間補，字幕才跟得上
  let now = 0;
  let at = 0;
  let dur = 0;
  const pos = () => now + (playing ? (performance.now() - at) / 1000 : 0);
  // App 給的（nookSet）；board 是 undefined 就是還沒拿到，先不畫背光
  const info = { title: '', channel: '', views: '', published: '', glow: true, card: true };
  let board;
  let cap = [];
  const report = (paused) => { if (t !== null) send({ kind: 'yt-progress', id, t, paused }); };
  // 字幕只放字卡：有字幕時關掉播放器自己的（字幕模組開播時才載入，每次開播再關一次）
  const ccOff = () => { if (cap.length) post({ event: 'command', func: 'unloadModule', args: ['captions'] }); };
  // 1 是播放中；從播放中變成別的（暫停 2、播完 0、緩衝 3 不算）就馬上回報
  const state = (s) => {
    if (s === 3) return;
    const was = playing;
    if (was) now = pos();
    at = performance.now();
    playing = s === 1;
    document.body.classList.toggle('playing', playing);
    if (was && !playing) report(true);
    // 播完：App 接著播收藏（電腦版）、歌單（手機聽歌）的下一支；同一次播完可能報兩次，只送一次
    if (s === 0 && !ended) send({ kind: 'yt-ended', id });
    ended = s === 0;
    if (!was && playing) ccOff();
    if (hold && playing) { held = true; play(false); }
  };
  window.addEventListener('message', (e) => {
    if (e.origin !== ORIGIN || e.source !== f.contentWindow || typeof e.data !== 'string') return;
    let m;
    try { m = JSON.parse(e.data); } catch (_) { return; }
    if (!m || typeof m !== 'object') return;
    if (!heard) {
      heard = true;
      for (const ev of ['onStateChange', 'onError']) post({ event: 'command', func: 'addEventListener', args: [ev] });
      volume();
    }
    const d = m.info;
    if ((m.event === 'infoDelivery' || m.event === 'initialDelivery') && d && typeof d === 'object') {
      if (Number.isFinite(d.duration) && d.duration > 0) dur = d.duration;
      if (Number.isFinite(d.currentTime)) {
        t = Math.min(86400, Math.max(0, Math.floor(d.currentTime)));
        now = d.currentTime;
        at = performance.now();
      }
      if (Number.isInteger(d.playerState)) state(d.playerState);
    } else if (m.event === 'onStateChange' && Number.isInteger(d)) {
      state(d);
    } else if (m.event === 'onError' && Number.isInteger(d)) {
      send({ kind: 'yt-error', code: d });
    }
  });
  // 播放器載好前重複打招呼（同 IFrame API），聽到回音就停
  const hello = setInterval(() => (heard ? clearInterval(hello) : post({ event: 'listening' })), 250);
  setInterval(() => { if (playing) report(false); }, 5000);
  // 播放器沒載到（剛好斷線）時 iframe 停在錯誤頁，不會自己好：載完了還沒回音就重載，最多 5 次
  let tries = 0;
  let retry = 0;
  const again = (ms) => {
    clearTimeout(retry);
    retry = setTimeout(() => {
      if (heard || tries > 5) return;
      tries += 1;
      if (tries <= 5) { f.src = f.src; again(20000); }
    }, ms);
  };
  f.addEventListener('load', () => again(4000));
  again(20000); // 有的平台載不到時不會送 load

  // 時間、進度條、字卡：每 0.25 秒對一次
  const clock = (s) => {
    s = Math.floor(s);
    const two = (n) => String(n).padStart(2, '0');
    const ms = `${two(Math.floor(s / 60) % 60)}:${two(s % 60)}`;
    return s >= 3600 ? `${Math.floor(s / 3600)}:${ms}` : ms;
  };
  const langOf = (s) => (/[가-힣]/.test(s) ? '韓文' : /[぀-ヿ]/.test(s) ? '日文' : /[一-鿿]/.test(s) ? '中文' : /[a-z]/i.test(s) ? '英文' : '');
  let lang = '';
  let shown = null;
  let swap = 0;
  const say = (a, b, c) => {
    const key = [a, b, c].join('\n');
    if (key === shown) return;
    shown = key;
    for (const i of ['now', 'next']) $(i).style.opacity = 0;
    clearTimeout(swap);
    swap = setTimeout(() => {
      $('now').textContent = a; $('next').textContent = b; $('src').textContent = c;
      for (const i of ['now', 'next']) $(i).style.opacity = '';
    }, 350);
  };
  const tick = () => {
    const s = pos();
    const ms = s * 1000;
    $('time').textContent = `${clock(s)} / ${dur ? clock(dur) : '--:--'}`;
    $('prog').style.setProperty('--p', `${dur ? Math.min(100, (s / dur) * 100) : 0}%`);
    const i = cap.findIndex(([from, len]) => from <= ms && ms < from + len);
    if (!heard && tries) say(tries > 5 ? '影片載不到' : '影片載不到，正在再試…', tries > 5 ? '檢查網路，關掉再開一次' : '', '');
    else if (i >= 0) say(cap[i][2], cap[i + 1] ? cap[i + 1][2] : '', lang ? `字幕 · ${lang}` : '字幕');
    else say(info.title, [info.channel, info.views].filter(Boolean).join(' · '), '');
  };
  setInterval(tick, 250);

  // 背光：每 2 秒看現在該是哪一格，換了才畫
  const K = 1 / 0.12; // 邊緣取畫面的 12%
  const ambs = [...document.querySelectorAll('.amb')];
  const images = new Map();
  const load = (u) => {
    if (!images.has(u)) images.set(u, new Promise((ok, no) => { const im = new Image(); im.onload = () => ok(im); im.onerror = no; im.src = u; }));
    return images.get(u);
  };
  // 整格放大時第 i 格的 background-position；邊條只顯示那一格靠邊的 12%（end=0 上／左緣、1 下／右緣）
  const cell = (n, i) => (n > 1 ? (i / (n - 1)) * 100 : 0);
  const edge = (n, i, end) => (((i + end) * K - end) / (n * K - 1)) * 100;
  let cur = 0;
  let drawn = '';
  // 換到 url 這張圖（cols×rows 格）的第 (c, r) 格：畫在下面那層，淡入後把舊的那層收掉
  const show = (url, cols, rows, c, r) => {
    const key = `${url} ${c} ${r}`;
    if (key === drawn) return;
    drawn = key;
    const next = ambs[1 - cur];
    const prev = ambs[cur];
    const [base, top, bottom, left, right, aurora] = next.querySelectorAll('i');
    const tile = `${cols * 100}% ${rows * 100}%`;
    const tall = `${cols * 100}% ${rows * K * 100}%`;
    const wide = `${cols * K * 100}% ${rows * 100}%`;
    for (const [el, size, x, y] of [
      [base, tile, cell(cols, c), cell(rows, r)], [aurora, tile, cell(cols, c), cell(rows, r)],
      [top, tall, cell(cols, c), edge(rows, r, 0)], [bottom, tall, cell(cols, c), edge(rows, r, 1)],
      [left, wide, edge(cols, c, 0), cell(rows, r)], [right, wide, edge(cols, c, 1), cell(rows, r)],
    ]) Object.assign(el.style, { backgroundImage: `url(${JSON.stringify(url)})`, backgroundSize: size, backgroundPosition: `${x}% ${y}%` });
    next.style.zIndex = 1;
    prev.style.zIndex = 0;
    next.classList.add('on');
    cur = 1 - cur;
    setTimeout(() => { if (ambs[cur] !== prev) prev.classList.remove('on'); }, 2000);
  };
  let thumbs = null;
  const loadThumbs = async () => {
    const img = (n) => `https://i.ytimg.com/vi/${id}/${n}.jpg`;
    // 沒有 maxres 時 YouTube 回 120 寬的灰圖或 404，改用 hqdefault
    let cover = img('maxresdefault');
    try { if ((await load(cover)).naturalWidth <= 120) throw 0; } catch (_) { cover = img('hqdefault'); }
    const all = [cover, img(1), img(2), img(3)];
    const got = await Promise.allSettled(all.map(load));
    return all.filter((_, i) => got[i].status === 'fulfilled');
  };
  let busy = false;
  const glow = async () => {
    if (busy || !info.glow || board === undefined) return;
    busy = true;
    try {
      if (board) {
        const per = board.cols * board.rows;
        const fr = Math.min(board.count - 1, Math.floor((pos() * 1000) / board.ms));
        const url = board.url.replaceAll('$M', Math.floor(fr / per));
        let im;
        try { im = await load(url); } catch (_) { if (!drawn) board = null; return; }
        // 最後一張大圖可能不滿，格數照實際圖的大小算
        show(url, Math.round(im.naturalWidth / board.w) || 1, Math.round(im.naturalHeight / board.h) || 1, fr % board.cols, Math.floor((fr % per) / board.cols));
      } else {
        thumbs = thumbs || await loadThumbs();
        if (thumbs.length) show(thumbs[Math.floor(performance.now() / 20000) % thumbs.length], 1, 1, 0, 0);
      }
    } finally { busy = false; }
  };
  setInterval(glow, 2000);

  const cardOn = (on) => { document.body.classList.toggle('off', !on); $('tog').textContent = on ? '字卡 ON' : '字卡 OFF'; $('tog').setAttribute('aria-pressed', on); };
  $('tog').onclick = () => { info.card = !info.card; cardOn(info.card); send({ kind: 'yt-card', on: info.card }); };
  // App 給的：標題那些、背光和字卡開不開、切到別頁沒有（hold）、{ board, cap }（問 YouTube 拿到才給；拿不到給 board: null）
  window.nookSet = (o) => {
    if (o.cap) { cap = o.cap; lang = langOf(cap.map((x) => x[2]).join('')); if (playing) ccOff(); }
    if ('board' in o) board = o.board;
    if ('vol' in o) { vol = o.vol; volume(); }
    if ('hold' in o && o.hold !== hold) {
      hold = o.hold;
      if (hold && playing) { held = true; play(false); }
      resume();
    }
    for (const k of Object.keys(info)) if (k in o) info[k] = o[k];
    $('ti').textContent = info.title ? ` · ${info.title}` : '';
    $('meta').textContent = [info.channel, info.views, info.published].filter(Boolean).join(' · ');
    document.body.classList.toggle('noglow', !info.glow);
    cardOn(info.card);
    tick();
    glow();
  };
  send({ kind: 'yt-ready' });
};
if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', nookYt, { once: true });
else nookYt();
