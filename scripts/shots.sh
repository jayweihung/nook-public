#!/bin/bash
# 截 Nook 電腦版幾頁給人看（#692）：開本機假後端（tests/fake_backend.py，資料寫死），debug build 的 nook 每頁開一次、
# 等畫好、截自己的視窗、離開（NOOK_OPEN＋NOOK_INPUT 的 shot:、quit，見 main.rs 的 debug_input）。
# 用法：scripts/shots.sh <放 png 的資料夾> [頁…]；頁不給就截下面 PAGES 那幾頁。成功的每頁印「<頁> <png 路徑>」，有一頁沒截到結束碼 1。
# 只支援 macOS（screencapture）；Windows、Linux 版還沒有截圖。系統要給跑它的終端機或程式「螢幕錄製」權限，不然截到的是空的桌面。
# NOOK_BIN 指定現成的 debug 執行檔就不編；不然在 Mac 的編譯鎖裡用省電核心編 nook-desktop（debug）。
set -euo pipefail
out=${1:?用法：scripts/shots.sh <放 png 的資料夾> [頁…]}; shift
[ "$(uname)" = Darwin ] || { echo "只支援 macOS：截圖用系統的 screencapture"; exit 2; }
PAGES=(books media wiki: chip chip:sim:counter:wave)
[ $# -gt 0 ] && PAGES=("$@")
cd "$(dirname "$0")/.."
mkdir -p "$out"; out=$(cd "$out" && pwd)
bin=${NOOK_BIN:-}
if [ -z "$bin" ]; then
  export PATH=$HOME/.cargo/bin:$PATH
  mkdir -p ~/.cache/qt-app
  lockf -k -t 1800 ~/.cache/qt-app/mac-heavy.lock taskpolicy -b nice -n 10 cargo build -q -j 2 --locked -p nook-desktop
  bin=$(cargo metadata --format-version 1 --no-deps | python3 -I -c 'import json,sys;print(json.load(sys.stdin)["target_directory"])')/debug/nook
fi
[ -x "$bin" ] || { echo "沒有執行檔：$bin"; exit 2; }
t=$(mktemp -d "${TMPDIR:-/tmp}/nook-shots.XXXXXX")
fake=
cleanup() { [ -n "$fake" ] && { kill "$fake" 2>/dev/null; wait "$fake" 2>/dev/null || true; }; rm -rf "$t"; }
trap cleanup EXIT
python3 -I tests/fake_backend.py 0 > "$t/port" 2> "$t/fake.log" & fake=$!
for _ in $(seq 50); do [ -s "$t/port" ] && break; sleep 0.1; done
port=$(head -1 "$t/port"); [ -n "$port" ] || { echo "假後端沒起來"; cat "$t/fake.log"; exit 1; }
bad=0
for pg in "${PAGES[@]}"; do
  png=$out/$(printf %s "${pg:-books}" | tr -c 'A-Za-z0-9_-' -)
  png=${png%-}.png; rm -f "$png"
  # 每頁一個新的 TMPDIR：nook 帶 NOOK_TOKEN 時把書、上次開哪頁都放在 TMPDIR/nook-dev，不碰正式裝的 Nook
  home=$(mktemp -d "$t/run.XXXXXX")
  env TMPDIR="$home/" NOOK_API="http://127.0.0.1:$port" NOOK_TOKEN=fake NOOK_WINDOW=1600x1000 \
    NOOK_OPEN="$([ "$pg" = books ] || printf %s "$pg")" NOOK_INPUT="w${WAIT:-6} shot:$png quit" \
    "$bin" > "$home/log" 2>&1 & pid=$!
  for _ in $(seq 120); do kill -0 "$pid" 2>/dev/null || break; sleep 0.5; done
  kill "$pid" 2>/dev/null && { echo "$pg：60 秒沒結束，關掉" >&2; }
  wait "$pid" 2>/dev/null || true
  if grep -qF "nook: shot $png ok" "$home/log" && [ -s "$png" ]; then echo "$pg $png"
  else bad=1; echo "$pg：沒截到" >&2; grep 'nook: shot\|panicked' "$home/log" >&2 || tail -5 "$home/log" >&2; fi
done
exit $bad
