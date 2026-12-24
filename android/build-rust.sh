#!/usr/bin/env bash
# 用 NDK 編 libnook_jni.so，放到 $1/arm64-v8a（真機和 Apple 晶片 Mac 的模擬器）。照 qt-app/android/build-rust.sh。
# 要 ANDROID_NDK_HOME，或 ANDROID_HOME 底下的 ndk/<版本>（取最新的那個）。
set -euo pipefail
out=${1:?用法：build-rust.sh <jniLibs 資料夾> [release]}
profile=${2:-debug}
root=$(cd "$(dirname "$0")/.." && pwd)
sdk=${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Library/Android/sdk}}
ndk=${ANDROID_NDK_HOME:-$(ls -d "$sdk"/ndk/* 2>/dev/null | sort -V | tail -1)}
[ -d "$ndk" ] || { echo "找不到 NDK（設 ANDROID_NDK_HOME，或用 sdkmanager 裝 ndk）" >&2; exit 1; }
case "$(uname -s)" in
  Darwin) host=darwin-x86_64 ;; # Apple 晶片也是這個資料夾名
  Linux) host=linux-x86_64 ;;
  *) echo "Windows 還沒支援，請在 Mac 或 Linux 編" >&2; exit 1 ;;
esac
bin=$ndk/toolchains/llvm/prebuilt/$host/bin
api=30 # 跟 minSdk 一樣
flag=(); [ "$profile" = release ] && flag=(--release)
target=aarch64-linux-android
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$bin/$target$api-clang" CC_aarch64_linux_android="$bin/$target$api-clang" AR_aarch64_linux_android="$bin/llvm-ar"
cargo build --manifest-path "$root/Cargo.toml" -p nook-jni --target "$target" ${CARGO_JOBS:+-j "$CARGO_JOBS"} ${flag[@]+"${flag[@]}"}
mkdir -p "$out/arm64-v8a"
cp "${CARGO_TARGET_DIR:-$root/target}/$target/$profile/libnook_jni.so" "$out/arm64-v8a/"
