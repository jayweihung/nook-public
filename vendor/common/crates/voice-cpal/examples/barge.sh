#!/bin/bash
# 把 examples/barge.rs 包成一個 .app（macOS 的麥克風只給有寫用途的 App）。不裝、不登入、不連網。
#   examples/barge.sh <輸出資料夾> <聲音.raw>（念稿幾段，最後兩個是「請你插話」「請你安靜」，共五個）   # 24000 Hz 單聲道 s16le，例如 say --data-format=LEI16@24000
# 跑：按兩下，或 open -W "<輸出>/Natasha 插話測試.app"；結果在 ~/natasha-barge.txt
set -euo pipefail
out=$1
shift
app="$out/Natasha 插話測試.app"
here=$(cd "$(dirname "$0")/.." && pwd)
(cd "$here" && cargo build --release --features mic --example barge)
bin="${CARGO_TARGET_DIR:-$here/../../target}/release/examples/barge"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/barge"
i=0
for f in "$@"; do
  i=$((i + 1))
  cp "$f" "$app/Contents/Resources/$i.raw"
done
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>barge</string>
  <key>CFBundleIdentifier</key><string>org.quarktech.barge-check</string>
  <key>CFBundleName</key><string>Natasha 插話測試</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>1</string>
  <key>LSUIElement</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>量 Natasha 念的時候會不會被她自己的聲音打斷。聲音不存檔、不送出去，只記次數、時間和大小。</string>
</dict>
</plist>
PLIST
# 別的程式塞不進來借用麥克風：只開麥克風這一項
cat > "$out/barge.entitlements" <<'ENT'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>com.apple.security.device.audio-input</key><true/></dict></plist>
ENT
codesign --force -s - --options runtime --entitlements "$out/barge.entitlements" "$app"
codesign -v "$app"
echo "$app"
