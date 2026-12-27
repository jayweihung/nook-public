'use strict';
// 桌面影音的播放器：App 用 window.nook.* 叫它，它回報播到哪（kind: time／ended／error），
// App 那邊照回報的時間和收到的時刻推算現在位置（隱藏的頁面計時器可能被放慢，不靠它每 1/30 秒回報）。
(() => {
  const a = document.getElementById('a');
  const send = (m) => window.ipc && window.ipc.postMessage(JSON.stringify(m));
  const ms = (s) => Math.max(0, Math.round(s * 1000));
  // 剛換的那一集要從哪開始（秒）；載好、跳過去之前不回報，不然 App 會收到「0 秒、正在播」把續播位置存成 0
  let from = null;
  const report = () =>
    from === null && send({
      kind: 'time',
      ms: ms(a.currentTime),
      dur: Number.isFinite(a.duration) ? ms(a.duration) : null,
      playing: !a.paused && !a.ended,
    });
  let timer = null;
  const tick = (on) => {
    clearInterval(timer);
    timer = on ? setInterval(report, 100) : null;
  };
  let rate = 1;
  a.preservesPitch = true;
  a.addEventListener('loadedmetadata', () => {
    if (from !== null) a.currentTime = from;
    from = null;
    a.playbackRate = rate;
    report();
  });
  a.addEventListener('playing', () => { report(); tick(true); });
  a.addEventListener('pause', () => { tick(false); report(); });
  for (const e of ['seeked', 'ratechange', 'timeupdate', 'waiting']) a.addEventListener(e, report);
  a.addEventListener('ended', () => { tick(false); report(); send({ kind: 'ended' }); });
  a.addEventListener('error', () => { from = null; tick(false); send({ kind: 'error', code: a.error ? a.error.code : 0 }); });
  // 點過控制列，鍵盤就在這頁：Esc 交給 App 收
  addEventListener('keydown', (e) => { if (e.key === 'Escape') send({ kind: 'esc' }); });
  // 換一集、按停時上一個 play() 會被中斷（AbortError），不是「沒有播出來」；
  // 剛換的那集載不到（NotSupportedError）上面的 error 已經報過，再報 0 會蓋掉「重新載入中」
  const start = (fresh) =>
    a.play().catch((e) => {
      const name = e && e.name;
      if (name === 'AbortError' || (fresh && name === 'NotSupportedError')) return;
      send({ kind: 'error', code: 0 });
    });

  window.nook = {
    // hold：載好停在那裡，等使用者按播放
    play(url, startMs, r, hold) {
      rate = r;
      from = startMs / 1000;
      a.src = url;
      a.load();
      // App 叫的當下就要 play()：等 loadedmetadata 才叫，系統不算使用者按的，會擋（NotAllowedError）
      if (!hold) start(true);
    },
    toggle(on) { if (on) start(); else a.pause(); },
    seek(t) {
      const s = Math.max(0, t / 1000);
      // 還沒載好就換了位置：載好從新的那裡開始
      if (from !== null) from = s; else a.currentTime = s;
      report();
    },
    rate(r) { rate = r; a.playbackRate = r; },
    volume(v) { a.volume = Math.min(1, Math.max(0, v)); },
    stop() { from = null; tick(false); a.pause(); a.removeAttribute('src'); a.load(); },
  };
  send({ kind: 'ready' });
})();
