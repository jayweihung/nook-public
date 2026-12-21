#!/bin/bash
# 出版時給網站的「這版改了什麼」（#758；CI 的兩個出版步叫，寫進那版的 CHANGES.md 回成 changes）：
# 印 CHANGES.md 裡「上一次出版的 N < 版號 ≤ 這版 N」的每一條，一行「- …」，新的在前。
# 用法：scripts/changes-since.sh <上一次出版的 commit 數，沒有就給空字串> <這版 commit 數> <mac|android>
# 分平台（同 nook-core changes::parse_for）：mac 不列「手機：」開頭的，android 不列「電腦版：」開頭的。
# 上一次沒有：只印不大於這版的最新一版。都沒有（只改了內部的）就印「- 小地方修正和改進」。
set -euo pipefail
from=${1-} to=${2:?用法：scripts/changes-since.sh <上一版 N 或空字串> <這版 N> <mac|android>} os=${3:-}
cd "$(dirname "$0")/.."
case $to in ""|*[!0-9]*) echo "這版 N 要是數字：$to" >&2; exit 2 ;; esac
case $from in *[!0-9]*) echo "上一版 N 要是數字或空的：$from" >&2; exit 2 ;; esac
case $os in mac) skip='- 手機：' ;; android) skip='- 電腦版：' ;; *) echo "平台要是 mac 或 android：$os" >&2; exit 2 ;; esac
if [ -z "$from" ]; then
  top=$(sed -nE 's/^## 0\.1\.([0-9]+)（.*/\1/p' CHANGES.md 2>/dev/null | awk -v b="$to" '$1 + 0 <= b + 0' | head -1 || true)
  from=$(( ${top:-1} - 1 ))
fi
out=$(LC_ALL=C awk -v a="$from" -v b="$to" '
  /^## 0\.1\.[0-9]+/ { n = $2; sub(/^0\.1\./, "", n); sub(/[^0-9].*$/, "", n); on = (n + 0 > a + 0 && n + 0 <= b + 0); next }
  /^- / && on && index($0, s) != 1 { print }' s="$skip" CHANGES.md 2>/dev/null || true)
printf '%s\n' "${out:-- 小地方修正和改進}"
