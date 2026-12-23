'use strict';
// 桌面影音的播放器：App 用 window.nook.* 叫它，它回報播到哪（kind: time／ended／error），
// App 那邊照回報的時間和收到的時刻推算現在位置（隱藏的頁面計時器可能被放慢，不靠它每 1/30 秒回報）。
(() => {
  const a = document.getElementById('a');
  const send = (m) => window.ipc && window.ipc.postMessage(JSON.stringify(m));
  const ms = (s) => Math.max(0, Math.round(s * 1000));
  const report = () =>
    send({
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
  a.addEventListener('playing', () => { report(); tick(true); });
  a.addEventListener('pause', () => { tick(false); report(); });
  for (const e of ['seeked', 'loadedmetadata', 'ratechange', 'timeupdate', 'waiting']) a.addEventListener(e, report);
  a.addEventListener('ended', () => { tick(false); report(); send({ kind: 'ended' }); });
  a.addEventListener('error', () => { tick(false); send({ kind: 'error', code: a.error ? a.error.code : 0 }); });
  // 點過控制列，鍵盤就在這頁：Esc 交給 App 收
  addEventListener('keydown', (e) => { if (e.key === 'Escape') send({ kind: 'esc' }); });
  const start = () => a.play().catch(() => send({ kind: 'error', code: 0 }));

  window.nook = {
    // hold：載好停在那裡，等使用者按播放
    play(url, startMs, r, hold) {
      rate = r;
      a.addEventListener('loadedmetadata', () => {
        a.currentTime = startMs / 1000;
        a.playbackRate = rate;
        if (!hold) start();
      }, { once: true });
      a.src = url;
      a.load();
    },
    toggle(on) { if (on) start(); else a.pause(); },
    seek(t) { a.currentTime = Math.max(0, t / 1000); report(); },
    rate(r) { rate = r; a.playbackRate = r; },
    volume(v) { a.volume = Math.min(1, Math.max(0, v)); },
    stop() { tick(false); a.pause(); a.removeAttribute('src'); a.load(); },
  };
  send({ kind: 'ready' });
})();
