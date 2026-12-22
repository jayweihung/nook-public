#!/bin/bash
# CI 的「出版 Nook 電腦版」那步叫（#539；.ci/mac/dmg.sh，在 Mac Studio）：編 Nook.app、包成 .dmg。手動包也用它。
# 用法：scripts/mac-dmg.sh <40 碼 sha> <commit 數> <放 .dmg 的資料夾>；成功時最後一行印「<.dmg 路徑> <sha256>」。
# APP_TAR=1：Nook.app 也打成 <資料夾>/Nook.app.tar（不帶 ._ 檔）。
# ad-hoc 簽章（codesign -s -）：沒有 Developer ID、沒公證，瀏覽器下載的第一次打開會被系統擋。
set -euo pipefail
sha=$1 n=$2 out=$3 v=0.1.$2
cd "$(dirname "$0")/.."
[ "$(git rev-parse HEAD)" = "$sha" ] || { echo "這裡不是 ${sha:0:7}（是 $(git rev-parse --short HEAD)）"; exit 1; }
[ "$(git rev-list --count HEAD)" = "$n" ] || { echo "commit 數不是 $n"; exit 1; }
[ -z "$(git status --porcelain --untracked-files=all)" ] || { echo "有沒 commit 或沒追蹤的檔"; git status --short | head; exit 1; }
# 「這版改了什麼」（#758）：CHANGES.md 最上面那版不能比要出的大（App 照版號列，寫大了會到下一版才出現）
top=$(sed -nE 's/^## 0\.1\.([0-9]+)（.*/\1/p' CHANGES.md | head -1)
[ -n "$top" ] && [ "$top" -le "$n" ] || { echo "CHANGES.md 最上面那版（0.1.${top:-?}）比要出的 0.1.$n 大，或沒有版本標題"; exit 1; }
export PATH=$HOME/.cargo/bin:$PATH
# 沒風扇的 Air 是站長在用的：排同一把鎖、只用省電核心、同時編 2 個；核心多的（Mac Studio）用一般核心、同時編 6 個。等 30 分鐘還沒輪到，lockf 回 75
J=2 LOW="taskpolicy -b"; [ "$(sysctl -n hw.ncpu)" -lt 14 ] || { J=6; LOW=; }
mkdir -p ~/.cache/qt-app
lockf -k -t 1800 ~/.cache/qt-app/mac-heavy.lock $LOW nice -n 10 cargo build -q -j $J --release --locked -p nook-desktop
# 設定頁拿這個字串跟網站比新舊（crates/nook-desktop/build.rs），編到舊快取就不出
grep -qaF "$v+${sha:0:7}" target/release/nook || { echo "執行檔裡的版本不是 $v+${sha:0:7}"; exit 1; }
t=$(mktemp -d "${TMPDIR:-/tmp}/nook-dmg.XXXXXX"); trap 'rm -rf "$t"' EXIT
app=$t/src/Nook.app
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$out"
cp target/release/nook "$app/Contents/MacOS/"
cp assets/logo/nook.icns "$app/Contents/Resources/"
cp assets/macos/Info.plist "$app/Contents/"
plutil -replace CFBundleShortVersionString -string "$v" "$app/Contents/Info.plist"
plutil -replace CFBundleVersion -string "$n" "$app/Contents/Info.plist"
codesign --force -s - --identifier org.quarktech.nook "$app"
codesign --verify --strict "$app"
ln -s /Applications "$t/src/Applications"
mk() { hdiutil create -quiet -volname "Nook $v" -srcfolder "$t/src" -fs HFS+ -format UDZO -ov "$t/a.dmg"; }
mk || { sleep 5; mk; }   # hdiutil 偶爾說 Resource busy
hdiutil verify -quiet "$t/a.dmg"
mv "$t/a.dmg" "$out/Nook-$v.dmg"
[ -z "${APP_TAR:-}" ] || COPYFILE_DISABLE=1 tar --no-mac-metadata -cf "$out/Nook.app.tar" -C "$t/src" Nook.app
# 這台的「應用程式」裡有 Nook 就一起換成這版（點 Dock 圖示就是最新）；只換新的，正在跑的那支不動，它自己會說要重開。
# 換不成只提醒，不擋出版
at=~/Applications/Nook.app
if old=$(plutil -extract CFBundleVersion raw -o - "$at/Contents/Info.plist" 2>/dev/null) && [ "$old" -lt "$n" ]; then
  side=~/Applications/.Nook-new.app
  { rm -rf "$side" && ditto "$app" "$side" && mv "$at" "$t/old.app" && { mv "$side" "$at" || { mv "$t/old.app" "$at"; false; }; }; } ||
    echo "這台的 $at 沒換成 $v"
fi
echo "$out/Nook-$v.dmg $(shasum -a 256 "$out/Nook-$v.dmg" | cut -d' ' -f1)"
