#!/bin/bash
# 裝（或更新）Mac 上抓熱門資料的兩個排程：程式複製到 Nook 的資料夾，不跑工作樹裡改到一半的檔。
# 用法：trend/install-mac.sh <last30days.py 的完整路徑>    說明：docs/trend.md
set -euo pipefail
l30=${1:?用法：trend/install-mac.sh <last30days.py 的完整路徑>}
[ -f "$l30" ] || { echo "找不到 $l30" >&2; exit 1; }
node=$(command -v node) || { echo "找不到 node" >&2; exit 1; }
# last30days 要 Python 3.12 以上；排程的 PATH 先找到的常是系統的 3.9，所以把找到的完整路徑寫進排程
python=
for p in "${PYTHON:-}" python3 python3.14 python3.13 python3.12 /opt/homebrew/bin/python3.1[2-9]; do
  p=$(command -v "$p" 2>/dev/null) && "$p" -c 'import sys; sys.exit(sys.version_info < (3, 12))' 2>/dev/null && { python=$p; break; }
done
[ -n "$python" ] || { echo "找不到 Python 3.12 以上（brew install python@3.13，或設 PYTHON）" >&2; exit 1; }
src=$(cd "$(dirname "$0")" && pwd)
nook="$HOME/Library/Application Support/Nook"
bin="$nook/trend-bin"
agents="$HOME/Library/LaunchAgents"
mkdir -p "$nook/trend" "$bin" "$agents"
chmod 700 "$nook/trend"
# 先複製成暫存檔再換名：每 20 秒跑一次的那個不會讀到一半的檔
for f in list.js push.js fetch.js; do cp "$src/$f" "$bin/$f.new"; mv -f "$bin/$f.new" "$bin/$f"; done

job() { # 名字 間隔秒數 fetch.js 的參數
  local label=$1 every=$2 arg=$3 plist="$agents/$1.plist"
  rm -f "$plist.new"
  plutil -create xml1 "$plist.new"
  plutil -insert Label -string "$label" "$plist.new"
  plutil -insert ProgramArguments -array "$plist.new"
  for a in "$node" "$bin/fetch.js" "$arg"; do plutil -insert ProgramArguments -string "$a" -append "$plist.new"; done
  plutil -insert EnvironmentVariables -dictionary "$plist.new"
  plutil -insert EnvironmentVariables.PATH -string "$(dirname "$node"):$HOME/.local/bin:/usr/bin:/bin" "$plist.new"
  plutil -insert EnvironmentVariables.PYTHON -string "$python" "$plist.new"
  plutil -insert StartInterval -integer "$every" "$plist.new"
  plutil -insert RunAtLoad -bool true "$plist.new"
  [ "$arg" != --run-poll ] || plutil -insert ProcessType -string Background "$plist.new"
  mv -f "$plist.new" "$plist"
  launchctl bootout "gui/$UID/$label" 2>/dev/null || true
  # bootout 還沒收完就 bootstrap 會失敗（錯誤 5）：等一下再試
  for _ in 1 2 3 4 5; do launchctl bootstrap "gui/$UID" "$plist" 2>/dev/null && { echo "裝好 $label"; return; }; sleep 1; done
  echo "$label 載入失敗" >&2; return 1
}
job org.quarktech.nook.trend 600 "$l30"
job org.quarktech.nook.trend-run 20 --run-poll
