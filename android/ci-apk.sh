#!/bin/bash
# CI 的「出版 Nook 手機版」那步叫（#538）：在 CI 的 Linux 機器上的 src/nook 編給站長手機的 APK。
# 用法：android/ci-apk.sh <40 碼 sha> <commit 數>；成功時最後一行印「<APK 路徑> <sha256>」。
# 編 release（不是 debuggable：adb run-as 讀不到資料、假後端不認；審查和資安審查 ee02ad9），拿掉 x86_64（模擬器才要）、zipalign、用這台的 debug 鑰匙重簽：站長手機上裝的都是這把簽的，換鑰匙就更新不上
# （換正式鑰匙見 #523 行動 63）。簽的鑰匙和放檔的地方分開（資安審查 #5915）。
set -euo pipefail
sha=$1 n=$2
cd "$(dirname "$0")/.."
[ "$(git rev-parse HEAD)" = "$sha" ] || { echo "src/nook 不是 ${sha:0:7}（是 $(git rev-parse --short HEAD)）"; exit 1; }
[ "$(git rev-list --count HEAD)" = "$n" ] || { echo "commit 數不是 $n"; exit 1; }
[ -z "$(git status --porcelain --untracked-files=all)" ] || { echo "src/nook 有沒 commit 或沒追蹤的檔"; git status --short | head; exit 1; }
# 「這版改了什麼」（#758）：CHANGES.md 最上面那版不能比要出的大（App 照版號列，寫大了會到下一版才出現）
top=$(sed -nE 's/^## 0\.1\.([0-9]+)（.*/\1/p' CHANGES.md | head -1)
[ -n "$top" ] && [ "$top" -le "$n" ] || { echo "CHANGES.md 最上面那版（0.1.${top:-?}）比要出的 0.1.$n 大，或沒有版本標題"; exit 1; }
export PATH=$HOME/.cargo/bin:$PATH ANDROID_HOME=${ANDROID_HOME:-$HOME/android-sdk}
(cd android && nice -n 10 ./gradlew -q assembleRelease --max-workers=2)
BT=$(ls -d "$ANDROID_HOME"/build-tools/* | sort -V | tail -1)
out=$HOME/ci-mobile/nook t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT
cp android/app/build/outputs/apk/release/app-release-unsigned.apk "$t/a.apk"
zip -q -d "$t/a.apk" 'lib/x86_64/*' 'META-INF/*'
"$BT/zipalign" -f -p 4 "$t/a.apk" "$t/b.apk"
"$BT/apksigner" sign --ks "$HOME/.android/debug.keystore" --ks-pass pass:android --ks-key-alias androiddebugkey "$t/b.apk"
"$BT/apksigner" verify "$t/b.apk"
b=$("$BT/aapt2" dump badging "$t/b.apk" | sed -n 1p)   # head 會讓 aapt2 吃 SIGPIPE（pipefail 141）
[ "$("$BT/aapt2" dump badging "$t/b.apk" | grep -c "^application-debuggable" || true)" = 0 ] || { echo "APK 是 debuggable，不出"; exit 1; }
case $b in *"versionCode='$n' versionName='0.1.$n+$(git rev-parse --short=7 HEAD)'"*) ;; *) echo "APK 的版本不對：$b"; exit 1 ;; esac
mkdir -p "$out"
find "$out" -maxdepth 1 -name 'Nook-*.apk' -delete
mv "$t/b.apk" "$out/Nook-0.1.$n.apk"
echo "$out/Nook-0.1.$n.apk $(sha256sum "$out/Nook-0.1.$n.apk" | cut -d' ' -f1)"
